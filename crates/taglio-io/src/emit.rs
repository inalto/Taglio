//! Flattening a project into drawable items for the exporters.
use crate::build::{Rgb, Warnings, finite};
use crate::raster;
use crate::{ConversionReport, ExportOptions, IoError, Progress, Result, tick};
use std::collections::BTreeMap;
use std::sync::Arc;
use taglio_document::resolve::{Resolver, VariableContext};
use taglio_document::{BitmapShape, Operation, ProcessMode, Project, Shape, ShapeKind};
use taglio_geometry::{Affine, PathData, Rect};

pub(crate) struct PathItem<'a> {
    pub shape: &'a Shape,
    pub op: Option<&'a Operation>,
    /// In workspace millimetres.
    pub path: PathData,
    pub color: Rgb,
    pub fill: bool,
    pub stroke: bool,
}
pub(crate) struct ImageItem<'a> {
    pub shape: &'a Shape,
    pub image: raster::Encoded,
    /// Maps the unit square (y up) to the workspace.
    pub transform: Affine,
}
pub(crate) enum Node<'a> {
    Group { shape: &'a Shape, children: Vec<Node<'a>> },
    Path(PathItem<'a>),
    Image(ImageItem<'a>),
}
pub(crate) struct Drawing<'a> {
    pub nodes: Vec<Node<'a>>,
    pub warn: Warnings,
    pub counts: BTreeMap<String, usize>,
}
impl<'a> Drawing<'a> {
    /// Everything drawable in drawing order, without groups.
    pub fn leaves(&self) -> Vec<&Node<'a>> {
        fn go<'n, 'a>(v: &'n [Node<'a>], out: &mut Vec<&'n Node<'a>>) {
            for n in v {
                match n {
                    Node::Group { children, .. } => go(children, out),
                    _ => out.push(n),
                }
            }
        }
        let mut out = vec![];
        go(&self.nodes, &mut out);
        out
    }
    pub fn bounds(&self) -> Option<Rect> {
        taglio_geometry::union_bounds(self.leaves().into_iter().map(|n| match n {
            Node::Path(p) => p.path.bounds(),
            Node::Image(i) => Some(i.transform.transform_rect_bbox(Rect::new(0.0, 0.0, 1.0, 1.0))),
            Node::Group { .. } => None,
        }))
    }
    /// Page covering the workspace, extended when the drawing reaches beyond it.
    pub fn page(&mut self, p: &Project) -> Rect {
        let w = p.workspace_rect();
        match self.bounds() {
            Some(b) if b.union(w) != w => {
                let page = b.union(w);
                if page.x0 < 0.0 || page.y0 < 0.0 {
                    self.warn.add("the drawing reaches beyond the left or bottom edge of the workspace; the page was extended and positions are relative to its corner");
                } else {
                    self.warn.add("the drawing is larger than the workspace; the page was extended");
                }
                page
            }
            _ => w,
        }
    }
    pub fn report(self, format: &str) -> ConversionReport {
        ConversionReport { format: format.into(), warnings: self.warn.into_vec(), counts: self.counts }
    }
}

struct Walk<'a, 'r, 'p> {
    project: &'a Project,
    resolver: &'r Resolver<'r>,
    images: bool,
    warn: Warnings,
    counts: BTreeMap<String, usize>,
    done: usize,
    total: usize,
    progress: &'r mut Progress<'p>,
}

/// Resolve the project into items. Progress covers 0..0.6.
pub(crate) fn collect<'a>(
    project: &'a Project,
    resolver: &Resolver<'_>,
    o: &ExportOptions,
    images: bool,
    progress: &mut Progress<'_>,
) -> Result<Drawing<'a>> {
    if !(o.tolerance.is_finite() && o.tolerance > 0.0) {
        return Err(IoError::Invalid("the export tolerance must be greater than zero".into()));
    }
    let roots: Vec<&Shape> = project.shapes.iter().map(|s| &**s).filter(|s| o.only.as_ref().is_none_or(|v| v.contains(&s.id))).collect();
    let mut total = 0;
    roots.iter().for_each(|s| s.walk(&mut |_| total += 1));
    let mut w =
        Walk { project, resolver, images, warn: Warnings::default(), counts: BTreeMap::new(), done: 0, total: total.max(1), progress };
    let mut nodes = vec![];
    for s in roots {
        w.shape(s, Affine::IDENTITY, &resolver.vars, &mut nodes)?;
    }
    if nodes.is_empty() {
        return Err(IoError::Invalid("there is nothing to export: no visible shapes were found".into()));
    }
    Ok(Drawing { nodes, warn: w.warn, counts: w.counts })
}
impl<'a> Walk<'a, '_, '_> {
    fn count(&mut self, k: &str) {
        *self.counts.entry(k.into()).or_default() += 1;
    }
    fn shape(&mut self, s: &'a Shape, m: Affine, vars: &VariableContext, out: &mut Vec<Node<'a>>) -> Result<()> {
        if !s.visible {
            self.warn.add("a hidden shape was not exported");
            return Ok(());
        }
        self.done += 1;
        tick(self.progress, 0.6 * (self.done as f64 / self.total as f64).min(1.0))?;
        let m = m * s.transform;
        match &s.kind {
            ShapeKind::Group { children } => {
                let mut v = vec![];
                for c in children {
                    self.shape(c, m, vars, &mut v)?;
                }
                if !v.is_empty() {
                    self.count("groups");
                    out.push(Node::Group { shape: s, children: v });
                }
            }
            ShapeKind::Array(a) => {
                self.warn.add("an array was exported as separate copies");
                let mut v = vec![];
                for (i, t) in self.resolver.array_transforms(a, vars) {
                    let mut vars = vars.clone();
                    vars.offset += i as i64 * a.variable_step;
                    for c in &a.source {
                        self.shape(c, m * t, &vars, &mut v)?;
                    }
                }
                if !v.is_empty() {
                    self.count("groups");
                    out.push(Node::Group { shape: s, children: v });
                }
            }
            ShapeKind::Bitmap(b) => self.image(s, b, m, out)?,
            ShapeKind::Model(_) => self.warn.add("a relief cannot be exported and was left out"),
            _ => {
                let fail = |reason| IoError::Outline { shape: s.label().into(), reason };
                let p = self.resolver.outline(s, vars).map_err(fail)?;
                match s.kind {
                    ShapeKind::Text(_) => {
                        self.warn.add("text was flattened to paths and is no longer editable as text");
                        self.count("texts");
                    }
                    ShapeKind::Barcode(_) => {
                        self.warn.add("a barcode was flattened to paths");
                        self.count("barcodes");
                    }
                    _ => {}
                }
                let path = p.transformed(m);
                if !finite(&path) {
                    return Err(IoError::Invalid(format!("'{}' has invalid coordinates; fix or delete it before exporting", s.label())));
                }
                if path.contours.iter().all(|c| c.nodes.len() < 2) {
                    self.warn.add("an empty path was left out");
                    return Ok(());
                }
                let op = s.operation.and_then(|id| self.project.operation(id));
                if op.is_none() {
                    self.warn.add("a shape without an operation was exported in black");
                }
                let has = |f: fn(ProcessMode) -> bool| op.is_some_and(|o| o.layers.iter().any(|l| l.enabled && f(l.mode)));
                let fill = has(|m| matches!(m, ProcessMode::Fill | ProcessMode::OffsetFill));
                let stroke = !fill || has(|m| m == ProcessMode::Line);
                self.count("paths");
                out.push(Node::Path(PathItem { shape: s, op, path, color: op.map_or([0; 3], |o| o.color), fill, stroke }));
            }
        }
        Ok(())
    }
    fn image(&mut self, s: &'a Shape, b: &BitmapShape, m: Affine, out: &mut Vec<Node<'a>>) -> Result<()> {
        if !self.images {
            self.warn.add("the format cannot hold images; an image was left out");
            return Ok(());
        }
        let bytes = self.project.resources.get(&b.image).map(|r| r.bytes.clone()).filter(|b: &Arc<Vec<u8>>| !b.is_empty());
        let Some(bytes) = bytes else {
            return Err(IoError::Invalid(format!("the image file of '{}' is missing; relink it before exporting", s.label())));
        };
        if !(b.width > 0.0 && b.height > 0.0 && b.width.is_finite() && b.height.is_finite()) || !m.as_coeffs().iter().all(|v| v.is_finite())
        {
            return Err(IoError::Invalid(format!("the image '{}' has no valid size", s.label())));
        }
        if b.settings != Default::default() {
            self.warn.add("an image was exported with its original pixels, without the engraving adjustments");
        }
        let full = Rect::new(-b.width / 2.0, -b.height / 2.0, b.width / 2.0, b.height / 2.0);
        let (image, r) = raster::for_export(&bytes, full, b.crop, b.mask.as_ref())
            .map_err(|e| IoError::Invalid(format!("the image '{}' cannot be exported: {e}", s.label())))?;
        self.count("images");
        out.push(Node::Image(ImageItem { shape: s, image, transform: m * Affine::new([r.width(), 0.0, 0.0, r.height(), r.x0, r.y0]) }));
        Ok(())
    }
}

/// Decimal number with up to six places and no trailing zeros.
pub(crate) fn num(v: f64) -> String {
    let mut s = format!("{v:.6}");
    s.truncate(s.trim_end_matches('0').trim_end_matches('.').len());
    if s == "-0" { "0".into() } else { s }
}
