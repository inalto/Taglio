//! Test patterns as ready-to-use projects: shapes plus one operation per tested combination.
//!
//! Identifiers are derived from the parameters, so the same pattern is always identical. Give the
//! shapes new identifiers ([`Shape::duplicate`]) before inserting a pattern into a project that
//! may already contain it. Dark areas are filled, labels are single lines in "Taglio Stroke".
use crate::{ProductionError, Result, invalid};
use serde::{Deserialize, Serialize};
use taglio_document::{
    HAlign, Operation, OperationId, ProcessMode, ProcessSettings, Project, Shape, ShapeId, ShapeKind, TextShape, VAlign, content_hash,
};
use taglio_geometry::units::{Mm, MmPerSec, Percent};
use taglio_geometry::{PathData, Point, Polyline, Rect};

pub const LABEL_FONT: &str = "Taglio Stroke";
/// Smaller capitals cannot be read on most materials.
pub const MIN_LABEL_MM: f64 = 1.0;
/// Width of a character including spacing, relative to the capital height. Deliberately generous.
const CHAR_WIDTH: f64 = 0.85;
const MARGIN: f64 = 5.0;

/// Evenly spaced values, both ends included.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct Range {
    pub from: f64,
    pub to: f64,
    pub steps: u32,
}
impl Range {
    pub fn new(from: f64, to: f64, steps: u32) -> Self {
        Self { from, to, steps }
    }
    /// Checked values. `what` names the quantity in messages.
    pub fn values(&self, what: &str, lo: f64, hi: f64) -> Result<Vec<f64>> {
        if !(1..=30).contains(&self.steps) {
            return invalid(format!("{what}: use 1 to 30 steps"));
        }
        if !(self.from >= lo && self.from <= hi && self.to >= lo && self.to <= hi) {
            return invalid(format!("{what} must stay between {lo} and {hi}"));
        }
        if self.steps > 1 && self.from == self.to {
            return invalid(format!("{what}: all steps have the same value; change the range or use one step"));
        }
        let n = (self.steps - 1).max(1) as f64;
        // Rounding removes the noise of the division from labels and settings.
        Ok((0..self.steps).map(|i| ((self.from + (self.to - self.from) * i as f64 / n) * 1e4).round() / 1e4).collect())
    }
}
/// Short decimal text without trailing zeros.
fn num(v: f64) -> String {
    let s = format!("{v:.3}");
    let s = s.trim_end_matches('0').trim_end_matches('.');
    if s == "-0" { "0".into() } else { s.into() }
}

struct Sheet {
    seed: String,
    project: Project,
    shapes: usize,
    label: OperationId,
    label_height: f64,
}
impl Sheet {
    fn new(kind: &str, spec: &impl Serialize, label: &ProcessSettings, label_height: f64) -> Result<Self> {
        if !(MIN_LABEL_MM..=50.0).contains(&label_height) {
            return invalid(format!("labels must be {MIN_LABEL_MM} to 50 mm high to be readable"));
        }
        let mut s = Self {
            seed: format!("{kind}:{}", content_hash(spec)),
            project: Project::new(1.0, 1.0),
            shapes: 0,
            label: OperationId::from_name(""),
            label_height,
        };
        s.project.id = taglio_document::ProjectId::from_name(&s.seed);
        s.project.name = kind.into();
        s.project.operations.clear();
        s.label = s.operation("Labels", ProcessSettings { mode: ProcessMode::Line, ..label.clone() })?;
        Ok(s)
    }
    fn operation(&mut self, name: &str, settings: ProcessSettings) -> Result<OperationId> {
        if let Some(p) = settings.problems().first() {
            return invalid(format!("{name}: {p}"));
        }
        let i = self.project.operations.len();
        let mut o = Operation::new(i, settings.mode);
        o.id = OperationId::from_name(&format!("{}/op{i}", self.seed));
        o.name = name.into();
        o.layers = vec![settings];
        self.project.operations.push(o);
        Ok(self.project.operations[i].id)
    }
    fn add(&mut self, name: &str, mut s: Shape) {
        s.id = ShapeId::from_name(&format!("{}/shape{}", self.seed, self.shapes));
        s.name = name.into();
        self.shapes += 1;
        self.project.shapes.push(s.into());
    }
    fn rect(&mut self, name: &str, op: OperationId, r: Rect) {
        let c = r.center();
        self.add(name, Shape::new(ShapeKind::Rect { width: r.width(), height: r.height(), radius: 0.0 }, Some(op)).at(c.x, c.y));
    }
    fn width(&self, text: &str) -> f64 {
        text.chars().count() as f64 * self.label_height * CHAR_WIDTH
    }
    /// Text whose given corner or edge is at `p`; refuses text wider than `room`.
    fn text(&mut self, text: &str, p: Point, h: HAlign, v: VAlign, room: f64) -> Result<()> {
        if self.width(text) > room {
            return Err(ProductionError::Rejected(format!(
                "the label '{text}' does not fit into {room:.1} mm; enlarge the cells or use smaller labels"
            )));
        }
        let t = TextShape {
            text: text.into(),
            font: LABEL_FONT.into(),
            height: self.label_height,
            h_align: h,
            v_align: v,
            ..Default::default()
        };
        self.add(text, Shape::new(ShapeKind::Text(t), Some(self.label)).at(p.x, p.y));
        Ok(())
    }
    fn finish(mut self, w: f64, h: f64, notes: &str) -> Project {
        self.project.workspace = (w, h);
        self.project.notes = notes.into();
        self.project
    }
}
fn check_cell(w: f64, h: f64, gap: f64) -> Result<()> {
    if !(w >= 1.0 && h >= 1.0 && w <= 200.0 && h <= 200.0 && (0.5..=100.0).contains(&gap)) {
        return invalid("cells must be 1 to 200 mm wide and high with gaps of 0.5 to 100 mm");
    }
    Ok(())
}
/// Common size settings of all grids.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Cells {
    pub width: f64,
    pub height: f64,
    pub gap: f64,
    pub label_height: f64,
    /// Settings used to engrave the labels.
    pub label: ProcessSettings,
}
impl Default for Cells {
    fn default() -> Self {
        Self {
            width: 10.0,
            height: 8.0,
            gap: 2.5,
            label_height: 2.5,
            label: ProcessSettings { speed: MmPerSec(50.0), max_power: Percent(20.0), ..Default::default() },
        }
    }
}
struct AxisLabels<'a> {
    title: &'a str,
    values: Vec<String>,
}
/// Labelled grid; `make` returns the settings of a cell. Cells run from low to high `heat`.
fn matrix(
    kind: &str,
    spec: &impl Serialize,
    c: &Cells,
    x: AxisLabels,
    y: AxisLabels,
    notes: &str,
    make: impl Fn(usize, usize) -> (ProcessSettings, f64),
) -> Result<Project> {
    check_cell(c.width, c.height, c.gap)?;
    let mut s = Sheet::new(kind, spec, &c.label, c.label_height)?;
    let lh = c.label_height;
    if lh > c.height + c.gap * 0.5 {
        return Err(ProductionError::Rejected("the labels are higher than the cells; enlarge the cells or use smaller labels".into()));
    }
    let left = MARGIN + y.values.iter().map(|v| s.width(v)).fold(s.width(y.title), f64::max) + 2.0;
    let bottom = MARGIN + lh * 2.8 + 2.0;
    let (px, py) = (c.width + c.gap, c.height + c.gap);
    let (nx, ny) = (x.values.len(), y.values.len());
    let grid_w = nx as f64 * px - c.gap;
    let top = bottom + ny as f64 * py - c.gap;
    s.text(x.title, Point::new(left, MARGIN), HAlign::Left, VAlign::Baseline, f64::INFINITY)?;
    for (i, v) in x.values.iter().enumerate() {
        s.text(v, Point::new(left + i as f64 * px + c.width / 2.0, bottom - 2.0 - lh), HAlign::Center, VAlign::Baseline, px)?;
    }
    s.text(y.title, Point::new(MARGIN, top + 2.0), HAlign::Left, VAlign::Baseline, f64::INFINITY)?;
    for (j, v) in y.values.iter().enumerate() {
        s.text(v, Point::new(left - 2.0, bottom + j as f64 * py + c.height / 2.0), HAlign::Right, VAlign::Middle, f64::INFINITY)?;
    }
    let mut cells: Vec<(usize, usize, ProcessSettings, f64)> =
        (0..ny).flat_map(|j| (0..nx).map(move |i| (i, j))).map(|(i, j)| (i, j, make(i, j))).map(|(i, j, (p, h))| (i, j, p, h)).collect();
    // Gentle settings first: stop the job as soon as the material starts to suffer.
    cells.sort_by(|a, b| a.3.total_cmp(&b.3));
    for (i, j, p, _) in cells {
        let name = format!("{} {} / {} {}", y.title, y.values[j], x.title, x.values[i]);
        let op = s.operation(&name, p)?;
        let (x, y) = (left + i as f64 * px, bottom + j as f64 * py);
        s.rect(&name, op, Rect::new(x, y, x + c.width, y + c.height));
    }
    let title = s.width(x.title);
    Ok(s.finish(left + grid_w.max(title) + MARGIN, top + 2.0 + lh + MARGIN, notes))
}
fn labels(title: &str, v: &[f64]) -> (String, Vec<String>) {
    (title.into(), v.iter().map(|v| num(*v)).collect())
}

/// Speed against power.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct MaterialGrid {
    /// mm/s, one row each.
    pub speed: Range,
    /// Percent, one column each.
    pub power: Range,
    /// Everything else, including the mode (line, fill) and the line interval.
    pub base: ProcessSettings,
    pub cells: Cells,
}
impl Default for MaterialGrid {
    fn default() -> Self {
        Self {
            speed: Range::new(50.0, 250.0, 5),
            power: Range::new(10.0, 90.0, 5),
            base: ProcessSettings::with_mode(ProcessMode::Fill),
            cells: Cells::default(),
        }
    }
}
impl MaterialGrid {
    pub fn generate(&self) -> Result<Project> {
        let v = self.speed.values("speed", 0.01, 50_000.0)?;
        let p = self.power.values("power", 0.0, 100.0)?;
        let (xt, xs) = labels("Power %", &p);
        let (yt, ys) = labels("mm/s", &v);
        matrix(
            "Material test",
            self,
            &self.cells,
            AxisLabels { title: &xt, values: xs },
            AxisLabels { title: &yt, values: ys },
            "Choose the cell with the best result and copy its operation.",
            |i, j| {
                let s = ProcessSettings {
                    speed: MmPerSec(v[j]),
                    max_power: Percent(p[i]),
                    min_power: Percent(self.base.min_power.0.min(p[i])),
                    ..self.base.clone()
                };
                (s, p[i] / v[j])
            },
        )
    }
}
/// Pulse frequency against pulse length for MOPA fibre sources.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct PulseGrid {
    /// kHz, one column each.
    pub frequency: Range,
    /// Nanoseconds, one row each.
    pub q_pulse: Range,
    pub base: ProcessSettings,
    pub cells: Cells,
}
impl Default for PulseGrid {
    fn default() -> Self {
        let mut base = ProcessSettings::with_mode(ProcessMode::Fill);
        (base.speed, base.max_power, base.fill.interval) = (MmPerSec(1000.0), Percent(40.0), Mm(0.03));
        Self { frequency: Range::new(50.0, 500.0, 6), q_pulse: Range::new(20.0, 200.0, 5), base, cells: Cells::default() }
    }
}
impl PulseGrid {
    pub fn generate(&self) -> Result<Project> {
        let f = self.frequency.values("frequency", 1.0, 5000.0)?;
        let q = self.q_pulse.values("pulse length", 1.0, 2000.0)?;
        for (f, q) in f.iter().flat_map(|f| q.iter().map(move |q| (f, q))) {
            // A pulse must end before the next one starts.
            if f * 1e3 * q * 1e-9 >= 0.95 {
                return Err(ProductionError::Rejected(format!("pulses of {q} ns do not fit at {f} kHz; lower one of the ranges")));
            }
        }
        let (xt, xs) = labels("kHz", &f);
        let (yt, ys) = labels("ns", &q);
        matrix(
            "Pulse test",
            self,
            &self.cells,
            AxisLabels { title: &xt, values: xs },
            AxisLabels { title: &yt, values: ys },
            "Needs a source with adjustable frequency and pulse length.",
            |i, j| {
                let mut s = self.base.clone();
                (s.source.frequency_khz, s.source.q_pulse_ns) = (Some(f[i]), Some(q[j]));
                // Longer and rarer pulses carry more energy each.
                (s, q[j] / f[i])
            },
        )
    }
}
/// Row of filled squares with different line intervals.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct IntervalTest {
    /// Millimetres.
    pub interval: Range,
    pub base: ProcessSettings,
    pub cells: Cells,
}
impl Default for IntervalTest {
    fn default() -> Self {
        Self { interval: Range::new(0.05, 0.2, 7), base: ProcessSettings::with_mode(ProcessMode::Fill), cells: Cells::default() }
    }
}
impl IntervalTest {
    pub fn generate(&self) -> Result<Project> {
        let v = self.interval.values("line interval", 0.005, 5.0)?;
        if v.iter().any(|v| *v > self.cells.height / 3.0) {
            return Err(ProductionError::Rejected("the cells are too low to show the largest interval".into()));
        }
        let (xt, xs) = labels("Interval mm", &v);
        let mode = if self.base.mode == ProcessMode::OffsetFill { ProcessMode::OffsetFill } else { ProcessMode::Fill };
        matrix(
            "Interval test",
            self,
            &self.cells,
            AxisLabels { title: &xt, values: xs },
            AxisLabels { title: "", values: vec![String::new()] },
            "The best interval is the largest one without visible lines.",
            |i, _| {
                let mut s = ProcessSettings { mode, ..self.base.clone() };
                s.fill.interval = Mm(v[i]);
                (s, -v[i])
            },
        )
        .map(without_empty_labels)
    }
}
fn without_empty_labels(mut p: Project) -> Project {
    p.shapes.retain(|s| !matches!(&s.kind, ShapeKind::Text(t) if t.text.is_empty()));
    p
}
/// Lines at different heights: the thinnest line shows the focus.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct FocusTest {
    /// Z offsets in millimetres.
    pub z: Range,
    pub base: ProcessSettings,
    pub cells: Cells,
}
impl Default for FocusTest {
    fn default() -> Self {
        Self {
            z: Range::new(-3.0, 3.0, 13),
            base: ProcessSettings::with_mode(ProcessMode::Line),
            cells: Cells { width: 8.0, height: 15.0, ..Default::default() },
        }
    }
}
impl FocusTest {
    pub fn generate(&self) -> Result<Project> {
        let z = self.z.values("height", -200.0, 200.0)?;
        let c = &self.cells;
        check_cell(c.width, c.height, c.gap)?;
        let mut s = Sheet::new("Focus test", self, &c.label, c.label_height)?;
        let (bottom, pitch) = (MARGIN + c.label_height * 2.8 + 2.0, c.width + c.gap);
        s.text("Z mm", Point::new(MARGIN, MARGIN), HAlign::Left, VAlign::Baseline, f64::INFINITY)?;
        for (i, z) in z.iter().enumerate() {
            let x = MARGIN + (i as f64 + 0.5) * pitch;
            let name = format!("Z {}", num(*z));
            let op = s.operation(&name, ProcessSettings { mode: ProcessMode::Line, z_offset: Mm(*z), ..self.base.clone() })?;
            s.add(&name, Shape::path(PathData::line(Point::new(x, bottom), Point::new(x, bottom + c.height)), Some(op)));
            s.text(&num(*z), Point::new(x, bottom - 2.0 - c.label_height), HAlign::Center, VAlign::Baseline, pitch)?;
        }
        let w = (z.len() as f64 * pitch).max(s.width("Z mm"));
        Ok(s.finish(
            w + 2.0 * MARGIN,
            bottom + c.height + MARGIN,
            "Needs a motorised Z axis. The thinnest line is in focus; set the material height accordingly.",
        ))
    }
}
/// Comb with slots that a piece of the same material is pushed into. The slot that fits snugly
/// is labelled with the kerf.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct KerfComb {
    /// Measured material thickness.
    pub thickness: f64,
    /// Kerf values to try, in millimetres.
    pub kerf: Range,
    pub slot_depth: f64,
    /// Material between the slots.
    pub web: f64,
    pub cut: ProcessSettings,
    pub label: ProcessSettings,
    pub label_height: f64,
}
impl Default for KerfComb {
    fn default() -> Self {
        Self {
            thickness: 3.0,
            kerf: Range::new(0.0, 0.4, 9),
            slot_depth: 12.0,
            web: 8.0,
            cut: ProcessSettings::default(),
            label: Cells::default().label,
            label_height: 2.5,
        }
    }
}
impl KerfComb {
    pub fn generate(&self) -> Result<Project> {
        let k = self.kerf.values("kerf", -1.0, 3.0)?;
        if !(self.thickness >= 0.2
            && self.thickness <= 50.0
            && self.slot_depth >= 2.0
            && self.slot_depth <= 100.0
            && self.web >= 2.0
            && self.web <= 100.0)
        {
            return invalid("thickness 0.2 to 50 mm, slot depth and web 2 to 100 mm are required");
        }
        if let Some(k) = k.iter().find(|k| self.thickness - **k < 0.1) {
            return Err(ProductionError::Rejected(format!("a kerf of {k} mm leaves no slot in {} mm material", self.thickness)));
        }
        let mut s = Sheet::new("Kerf test", self, &self.label, self.label_height)?;
        // The kerf itself must not be compensated, otherwise there is nothing to measure.
        let cut = s.operation("Cut", ProcessSettings { mode: ProcessMode::Line, kerf: Mm(0.0), ..self.cut.clone() })?;
        let pitch = self.web + self.thickness;
        let width = pitch * k.len() as f64 + self.web;
        let height = self.slot_depth + self.label_height * 2.0 + 4.0;
        let (x0, y0) = (MARGIN, MARGIN);
        let mut p = vec![Point::new(x0, y0), Point::new(x0 + width, y0), Point::new(x0 + width, y0 + height)];
        for (i, k) in k.iter().enumerate().rev() {
            let (c, w) = (x0 + self.web / 2.0 + (i as f64 + 0.5) * pitch, (self.thickness - k) / 2.0);
            p.extend(
                [(c + w, height), (c + w, height - self.slot_depth), (c - w, height - self.slot_depth), (c - w, height)]
                    .map(|(x, y)| Point::new(x, y0 + y)),
            );
        }
        p.push(Point::new(x0, y0 + height));
        for (i, k) in k.iter().enumerate() {
            s.text(
                &num(*k),
                Point::new(x0 + self.web / 2.0 + (i as f64 + 0.5) * pitch, y0 + 2.0 + self.label_height * 0.5),
                HAlign::Center,
                VAlign::Baseline,
                pitch,
            )?;
        }
        s.add("Comb", Shape::path(PathData::from_polylines([Polyline::new(p, true)]), Some(cut)));
        let y1 = y0 + height + MARGIN;
        s.rect("Test piece", cut, Rect::new(x0, y1, x0 + 20.0, y1 + 20.0));
        Ok(s.finish(
            width.max(20.0) + 2.0 * MARGIN,
            y1 + 20.0 + MARGIN,
            "Push the edge of the test piece into the slots. The number at the slot that fits snugly is the kerf.",
        ))
    }
}
/// Crosses at known positions for measuring the distortion of a galvo field.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct FieldTest {
    /// Side of the square field in millimetres.
    pub field: f64,
    /// Crosses per side: 3 for nine points, up to 11.
    pub points: u32,
    /// Distance of the outer crosses from the edge of the field.
    pub margin: f64,
    pub cross: f64,
    pub base: ProcessSettings,
    pub label_height: f64,
}
impl Default for FieldTest {
    fn default() -> Self {
        Self { field: 110.0, points: 3, margin: 5.0, cross: 6.0, base: ProcessSettings::with_mode(ProcessMode::Line), label_height: 2.5 }
    }
}
impl FieldTest {
    /// Nominal positions, row by row from the bottom-left. Matches [`crate::galvo::GalvoCorrection::fit`].
    pub fn nominal(&self) -> Result<Vec<Point>> {
        if !(3..=11).contains(&self.points)
            || !(self.field >= 10.0 && self.field <= 1000.0)
            || !(self.margin >= 0.0)
            || !(self.cross >= 0.5)
        {
            return invalid("the field must be 10 to 1000 mm with 3 to 11 crosses per side");
        }
        let step = (self.field - 2.0 * self.margin) / (self.points - 1) as f64;
        if self.cross > step * 0.5 || self.margin < self.cross / 2.0 {
            return Err(ProductionError::Rejected("the crosses overlap or leave the field; use smaller crosses or another margin".into()));
        }
        Ok((0..self.points)
            .flat_map(|r| (0..self.points).map(move |c| (c, r)))
            .map(|(c, r)| Point::new(self.margin + c as f64 * step, self.margin + r as f64 * step))
            .collect())
    }
    pub fn generate(&self) -> Result<Project> {
        let pts = self.nominal()?;
        let mut s = Sheet::new("Field test", self, &self.base, self.label_height)?;
        let op = s.operation("Crosses", ProcessSettings { mode: ProcessMode::Line, ..self.base.clone() })?;
        let h = self.cross / 2.0;
        let room = (self.field - 2.0 * self.margin) / (self.points - 1) as f64 - h;
        for (i, p) in pts.iter().enumerate() {
            let line = |dx: f64, dy: f64| Polyline::new(vec![Point::new(p.x - dx, p.y - dy), Point::new(p.x + dx, p.y + dy)], false);
            s.add(&format!("Point {}", i + 1), Shape::path(PathData::from_polylines([line(h, 0.0), line(0.0, h)]), Some(op)));
            // Labels point inwards so that they stay inside the field.
            let (dx, ha) = if p.x > self.field / 2.0 + 1e-6 { (-0.6, HAlign::Right) } else { (0.6, HAlign::Left) };
            let (dy, va) = if p.y > self.field / 2.0 + 1e-6 { (-0.6, VAlign::Top) } else { (0.6, VAlign::Bottom) };
            s.text(&(i + 1).to_string(), Point::new(p.x + dx, p.y + dy), ha, va, room)?;
        }
        Ok(s.finish(self.field, self.field, "Measure the position of every cross and enter it in the galvo correction."))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::BTreeSet;
    /// Every shape has a valid operation, unique identifiers and lies inside the sheet.
    fn sane(p: &Project) {
        let ids: BTreeSet<_> = p.shapes.iter().map(|s| s.id).collect();
        assert_eq!(ids.len(), p.shapes.len());
        for s in &p.shapes {
            let o = p.operation(s.operation.unwrap()).unwrap();
            assert!(o.layers[0].problems().is_empty());
            let at = s.transform.translation();
            let r = p.workspace_rect();
            let b = match &s.kind {
                ShapeKind::Rect { width, height, .. } => Rect::from_center_size(at.to_point(), (*width, *height)),
                ShapeKind::Path { path } => path.bounds().unwrap(),
                ShapeKind::Text(t) => {
                    assert_eq!(t.font, LABEL_FONT);
                    assert!(t.height >= MIN_LABEL_MM && o.layers[0].mode == ProcessMode::Line && !t.text.is_empty());
                    Rect::from_points(at.to_point(), at.to_point())
                }
                k => panic!("{k:?}"),
            };
            assert!(b.x0 >= r.x0 && b.y0 >= r.y0 && b.x1 <= r.x1 && b.y1 <= r.y1, "{} {b:?} {r:?}", s.name);
        }
    }
    fn texts(p: &Project) -> Vec<String> {
        p.shapes.iter().filter_map(|s| if let ShapeKind::Text(t) = &s.kind { Some(t.text.clone()) } else { None }).collect()
    }
    #[test]
    fn material_grid() {
        let g = MaterialGrid::default();
        let p = g.generate().unwrap();
        sane(&p);
        assert_eq!((p.operations.len(), p.shapes.len()), (26, 25 + 12));
        assert_eq!(p, g.generate().unwrap());
        // The gentlest cell comes first, the harshest last.
        let l = |i: usize| (p.operations[i].layers[0].speed.0, p.operations[i].layers[0].max_power.0);
        assert_eq!((l(1), l(25)), ((250.0, 10.0), (50.0, 90.0)));
        assert!(texts(&p).contains(&"150".to_string()) && texts(&p).contains(&"Power %".to_string()));
        for bad in [
            MaterialGrid { power: Range::new(10.0, 120.0, 5), ..g.clone() },
            MaterialGrid { speed: Range::new(0.0, 100.0, 5), ..g.clone() },
            MaterialGrid { speed: Range::new(10.0, 100.0, 31), ..g.clone() },
            MaterialGrid { speed: Range::new(10.0, 10.0, 3), ..g.clone() },
            MaterialGrid { speed: Range::new(f64::NAN, 10.0, 3), ..g.clone() },
            MaterialGrid { cells: Cells { label_height: 0.5, ..Default::default() }, ..g.clone() },
            MaterialGrid { cells: Cells { width: 2.0, gap: 0.5, ..Default::default() }, ..g.clone() },
            MaterialGrid { cells: Cells { height: 1.0, gap: 0.5, ..Default::default() }, ..g },
        ] {
            assert!(bad.generate().is_err());
        }
    }
    #[test]
    fn other_grids() {
        let p = PulseGrid::default().generate().unwrap();
        sane(&p);
        assert_eq!(p.operations.len(), 31);
        assert!(p.operations[1..].iter().all(|o| o.layers[0].source.frequency_khz.is_some() && o.layers[0].source.q_pulse_ns.is_some()));
        assert!(
            PulseGrid { frequency: Range::new(500.0, 4000.0, 3), q_pulse: Range::new(100.0, 500.0, 3), ..Default::default() }
                .generate()
                .is_err()
        );
        let p = IntervalTest::default().generate().unwrap();
        sane(&p);
        let v: BTreeSet<String> = p.operations[1..].iter().map(|o| num(o.layers[0].fill.interval.0)).collect();
        assert_eq!(v.into_iter().collect::<Vec<_>>(), ["0.05", "0.075", "0.1", "0.125", "0.15", "0.175", "0.2"]);
        let p = FocusTest::default().generate().unwrap();
        sane(&p);
        assert_eq!((p.operations[1].layers[0].z_offset.0, p.operations[13].layers[0].z_offset.0), (-3.0, 3.0));
    }
    #[test]
    fn kerf_comb_slots_are_narrower_by_the_kerf() {
        let c = KerfComb { cut: ProcessSettings { kerf: Mm(0.1), ..Default::default() }, ..Default::default() };
        let p = c.generate().unwrap();
        sane(&p);
        let comb = p.shapes.iter().find(|s| s.name == "Comb").unwrap();
        let ShapeKind::Path { path } = &comb.kind else { panic!() };
        let area = path.contours[0].signed_area().abs();
        let slots: f64 = (0..9).map(|i| (3.0 - 0.05 * i as f64) * 12.0).sum();
        assert!((area - (107.0 * 21.0 - slots)).abs() < 1e-6);
        assert_eq!(p.operations[1].layers[0].kerf.0, 0.0);
        assert!(KerfComb { thickness: 0.3, ..c }.generate().is_err());
    }
    #[test]
    fn nine_points() {
        let f = FieldTest::default();
        let p = f.generate().unwrap();
        sane(&p);
        let n = f.nominal().unwrap();
        assert_eq!((n.len(), n[0], n[4], n[8]), (9, Point::new(5., 5.), Point::new(55., 55.), Point::new(105., 105.)));
        assert_eq!(texts(&p).len(), 9);
        assert!(FieldTest { cross: 60.0, ..f.clone() }.generate().is_err() && FieldTest { points: 2, ..f }.generate().is_err());
    }
}
