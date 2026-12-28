//! Assembling imported projects.
use crate::{ConversionReport, Imported, IoError, Result};
use std::collections::BTreeMap;
use std::sync::Arc;
use taglio_document::resolve::{NoOutlines, Resolver};
use taglio_document::{BitmapShape, Operation, OperationId, ProcessMode, ProcessSettings, Project, Resource, ResourceId, Shape, ShapeKind};
use taglio_geometry::{Affine, PathData};

pub(crate) type Rgb = [u8; 3];

/// Warnings in order of first appearance; repeated ones are counted.
#[derive(Default)]
pub(crate) struct Warnings(Vec<(String, usize)>);
impl Warnings {
    pub fn add(&mut self, w: impl Into<String>) {
        self.add_n(w, 1);
    }
    pub fn add_n(&mut self, w: impl Into<String>, n: usize) {
        if n == 0 {
            return;
        }
        let w = w.into();
        // Hostile files must not grow the report without bounds.
        let full = self.0.len() >= 500;
        let w = if full && !self.0.iter().any(|x| x.0 == w) { "further warnings were left out".into() } else { w };
        match self.0.iter_mut().find(|x| x.0 == w) {
            Some(x) => x.1 += n,
            None => self.0.push((w, n)),
        }
    }
    pub fn into_vec(self) -> Vec<String> {
        self.0.into_iter().map(|(w, n)| if n > 1 { format!("{w} ({n} times)") } else { w }).collect()
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub(crate) enum OpKind {
    Line,
    Fill,
    /// Filled first, then outlined in the same colour.
    FillLine,
    Image,
}

pub(crate) struct Builder {
    pub project: Project,
    pub warn: Warnings,
    pub counts: BTreeMap<String, usize>,
    ops: BTreeMap<(Rgb, OpKind, String), OperationId>,
}
impl Builder {
    pub fn new() -> Self {
        let mut project = Project::default();
        project.operations.clear();
        Self { project, warn: Warnings::default(), counts: BTreeMap::new(), ops: BTreeMap::new() }
    }
    /// Operation for a colour and mode, created on first use. `name` separates layers.
    pub fn op(&mut self, color: Rgb, kind: OpKind, name: &str) -> OperationId {
        let key = (color, kind, name.to_owned());
        if let Some(id) = self.ops.get(&key) {
            return *id;
        }
        let mode = match kind {
            OpKind::Line => ProcessMode::Line,
            OpKind::Fill | OpKind::FillLine => ProcessMode::Fill,
            OpKind::Image => ProcessMode::Image,
        };
        let mut o = Operation::new(self.project.operations.len(), mode);
        o.color = color;
        if kind == OpKind::FillLine {
            o.layers.push(ProcessSettings::with_mode(ProcessMode::Line));
        }
        if !name.is_empty() {
            o.name = name.into();
        }
        let id = o.id;
        self.project.operations.push(o);
        self.ops.insert(key, id);
        id
    }
    pub fn count(&mut self, what: &str) {
        *self.counts.entry(what.into()).or_default() += 1;
    }
    /// A path shape, or `None` when nothing is left of it or it has unusable coordinates.
    pub fn path(&mut self, p: PathData, op: OperationId, name: &str) -> Option<Shape> {
        if p.is_empty() {
            return None;
        }
        if !finite(&p) {
            self.warn.add("a path with invalid coordinates was skipped");
            return None;
        }
        self.count("paths");
        let mut s = Shape::path(p, Some(op));
        s.name = name.into();
        Some(s)
    }
    /// A drawn path with its fill and outline colours. Different colours need two shapes, because
    /// they belong to two operations.
    pub fn painted(&mut self, p: PathData, fill: Option<Rgb>, stroke: Option<Rgb>, name: &str) -> Option<Shape> {
        if fill == Some([255; 3]) {
            self.warn.add("a white filled shape was imported; delete it if it is only a background");
        }
        let (color, kind) = match (fill, stroke) {
            (Some(f), Some(s)) if f != s => {
                let ops = [self.op(f, OpKind::Fill, ""), self.op(s, OpKind::Line, "")];
                let v = ops.into_iter().filter_map(|op| self.path(p.clone(), op, "")).collect();
                return self.group(name, v);
            }
            (Some(f), Some(_)) => (f, OpKind::FillLine),
            (Some(f), None) => (f, OpKind::Fill),
            (None, Some(s)) => (s, OpKind::Line),
            (None, None) => return None,
        };
        let op = self.op(color, kind, "");
        self.path(p, op, name)
    }
    /// An image; `m` maps the unit square (y up) to the parent.
    pub fn bitmap(&mut self, image: ResourceId, m: Affine, op: OperationId, name: &str) -> Option<Shape> {
        let c = m.as_coeffs();
        let (w, h) = (c[0].hypot(c[1]), c[2].hypot(c[3]));
        if !(w > 1e-6 && h > 1e-6 && w.is_finite() && h.is_finite() && c[4].is_finite() && c[5].is_finite()) {
            self.warn.add("an image without a usable size was skipped");
            return None;
        }
        self.count("images");
        let kind = ShapeKind::Bitmap(BitmapShape { image, width: w, height: h, settings: Default::default(), mask: None, crop: None });
        let mut s = Shape::new(kind, Some(op));
        s.name = name.into();
        s.transform = m * Affine::new([1.0 / w, 0.0, 0.0, 1.0 / h, 0.5, 0.5]);
        Some(s)
    }
    pub fn resource(&mut self, name: String, source: Option<String>, bytes: Vec<u8>) -> ResourceId {
        self.project.add_resource(Resource::new(name, source, bytes))
    }
    pub fn group(&mut self, name: &str, mut children: Vec<Shape>) -> Option<Shape> {
        match children.len() {
            0 => None,
            1 => {
                let mut s = children.remove(0);
                if s.name.is_empty() {
                    s.name = name.into();
                }
                Some(s)
            }
            _ => {
                self.count("groups");
                let mut s = Shape::new(ShapeKind::Group { children: children.into_iter().map(Arc::new).collect() }, None);
                s.name = name.into();
                Some(s)
            }
        }
    }
    pub fn add(&mut self, s: Option<Shape>) {
        self.project.shapes.extend(s.map(Arc::new));
    }
    pub fn finish(mut self, format: &str) -> Imported {
        if self.project.shapes.is_empty() {
            self.warn.add("nothing that can be used was found in the file");
        }
        self.counts.insert("operations".into(), self.project.operations.len());
        Imported {
            project: self.project,
            report: ConversionReport { format: format.into(), warnings: self.warn.into_vec(), counts: self.counts },
        }
    }
}

pub(crate) fn finite(p: &PathData) -> bool {
    use taglio_geometry::Segment;
    // Far beyond any machine, and small enough to keep later arithmetic exact.
    let ok = |q: taglio_geometry::Point| q.x.abs() < 1e9 && q.y.abs() < 1e9;
    p.contours.iter().flat_map(|c| &c.nodes).all(|n| {
        ok(n.p)
            && match n.seg {
                Segment::Line => true,
                Segment::Arc { bulge } => bulge.is_finite(),
                Segment::Cubic { c1, c2 } => ok(c1) && ok(c2),
            }
    })
}

/// Scale everything about the bottom-left corner of the content.
pub(crate) fn scale_to_width(p: &mut Project, width: f64) -> Result<()> {
    let r = Resolver::new(&NoOutlines, p, "");
    let b = r.bounds_all(p.shapes.iter().map(|s| &**s)).filter(|b| b.width() > 1e-9);
    let b = b.ok_or_else(|| IoError::Invalid("the target width cannot be applied: the imported content has no width".into()))?;
    let k = width / b.width();
    let m = Affine::translate((b.x0, b.y0)) * Affine::scale(k) * Affine::translate((-b.x0, -b.y0));
    for s in &mut p.shapes {
        let s = Arc::make_mut(s);
        s.transform = m * s.transform;
    }
    Ok(())
}

/// Run a third-party parser; should it panic on hostile input, that becomes an error.
pub(crate) fn guard<T>(format: &'static str, f: impl FnOnce() -> Result<T>) -> Result<T> {
    std::panic::catch_unwind(std::panic::AssertUnwindSafe(f))
        .unwrap_or_else(|_| Err(crate::malformed(format, "the reader failed on damaged content")))
}
/// Text of a file whose encoding is not declared: UTF-8, UTF-16 with a mark, or Windows-1252.
pub(crate) fn decode_text(b: &[u8]) -> String {
    let wide = |be: bool| {
        let u: Vec<u16> = b[2..]
            .as_chunks::<2>()
            .0
            .iter()
            .map(|c| if be { u16::from_be_bytes([c[0], c[1]]) } else { u16::from_le_bytes([c[0], c[1]]) })
            .collect();
        String::from_utf16_lossy(&u)
    };
    match b {
        [0xFF, 0xFE, ..] => return wide(false),
        [0xFE, 0xFF, ..] => return wide(true),
        _ => {}
    }
    match std::str::from_utf8(b.strip_prefix(b"\xEF\xBB\xBF").unwrap_or(b)) {
        Ok(s) => s.into(),
        Err(_) => b.iter().map(|&c| cp1252(c)).collect(),
    }
}
fn cp1252(c: u8) -> char {
    const HIGH: [char; 32] = [
        '€', '\u{81}', '‚', 'ƒ', '„', '…', '†', '‡', 'ˆ', '‰', 'Š', '‹', 'Œ', '\u{8d}', 'Ž', '\u{8f}', '\u{90}', '‘', '’', '“', '”', '•',
        '–', '—', '˜', '™', 'š', '›', 'œ', '\u{9d}', 'ž', 'Ÿ',
    ];
    if (0x80..0xA0).contains(&c) { HIGH[c as usize - 0x80] } else { c as char }
}

/// True when closed contours of the same direction overlap by their bounds: the non-zero fill
/// rule would keep the common area, Taglio's even-odd rule leaves a hole.
pub(crate) fn overlapping_same_direction(p: &PathData) -> bool {
    if !(2..=400).contains(&p.contours.len()) {
        return false;
    }
    let v: Vec<_> = p.contours.iter().filter_map(|c| Some((c.bounds()?, c.signed_area() > 0.0))).collect();
    v.iter().enumerate().any(|(i, a)| {
        v[..i].iter().any(|b| {
            let r = a.0.intersect(b.0);
            a.1 == b.1 && r.width() > 1e-3 && r.height() > 1e-3
        })
    })
}
