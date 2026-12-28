//! Turning parametric shapes into geometry.
use crate::*;
use std::sync::Arc;
use taglio_geometry::nest::Rng;
use taglio_geometry::{Affine, PathData, Rect, union_bounds, warp};

/// Everything needed to evaluate variable text for one instance.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct VariableContext {
    pub sources: VariableSources,
    /// Added on top of the shape's own offset by arrays.
    pub offset: i64,
    /// Local date and time as ISO 8601; fixed so that results are reproducible.
    pub now: String,
}
/// Produces outlines for text and codes. Implemented by `taglio-text`.
pub trait OutlineProvider: Send + Sync {
    fn text(&self, t: &TextShape, ctx: &VariableContext) -> std::result::Result<PathData, String>;
    fn barcode(&self, b: &BarcodeShape, ctx: &VariableContext) -> std::result::Result<PathData, String>;
}
/// Provider without fonts; every text or code is an error.
pub struct NoOutlines;
impl OutlineProvider for NoOutlines {
    fn text(&self, _: &TextShape, _: &VariableContext) -> std::result::Result<PathData, String> {
        Err("no font system available".into())
    }
    fn barcode(&self, _: &BarcodeShape, _: &VariableContext) -> std::result::Result<PathData, String> {
        Err("no barcode generator available".into())
    }
}
pub struct Resolver<'a> {
    pub provider: &'a dyn OutlineProvider,
    pub vars: VariableContext,
}
/// A leaf shape placed in the workspace.
#[derive(Debug, Clone)]
pub struct Leaf<'a> {
    pub shape: &'a Shape,
    /// Local to workspace coordinates.
    pub transform: Affine,
    pub vars: VariableContext,
    /// Top-level ancestor.
    pub root: ShapeId,
    /// Innermost container, if any.
    pub group: Option<ShapeId>,
    /// Index of the array member, combined over nested arrays.
    pub instance: u64,
    pub priority: i32,
    pub cut_last: bool,
    pub locked: bool,
}
impl<'a> Resolver<'a> {
    pub fn new(provider: &'a dyn OutlineProvider, p: &Project, now: &str) -> Self {
        Self { provider, vars: VariableContext { sources: p.variables.clone(), offset: 0, now: now.into() } }
    }
    /// Local outline of a leaf. Raster shapes return their frame.
    pub fn outline(&self, s: &Shape, vars: &VariableContext) -> std::result::Result<Arc<PathData>, String> {
        let frame = |w: f64, h: f64| PathData::rect(Rect::new(-w / 2., -h / 2., w / 2., h / 2.), 0.0);
        Ok(Arc::new(match &s.kind {
            ShapeKind::Path { path } => return Ok(path.clone()),
            ShapeKind::Rect { width, height, radius } => {
                PathData::rect(Rect::new(-width / 2., -height / 2., width / 2., height / 2.), *radius)
            }
            ShapeKind::Ellipse { rx, ry } => PathData::ellipse(taglio_geometry::Point::ZERO, *rx, *ry),
            ShapeKind::Polygon { radius, sides } => {
                PathData::polygon(taglio_geometry::Point::ZERO, *radius, *sides).map_err(|e| e.to_string())?
            }
            ShapeKind::Text(t) => self.provider.text(t, vars)?,
            ShapeKind::Barcode(b) => self.provider.barcode(b, vars)?,
            ShapeKind::Bitmap(b) => match b.crop {
                Some(c) => PathData::rect(c, 0.0),
                None => frame(b.width, b.height),
            },
            ShapeKind::Model(m) => frame(m.width, m.height),
            ShapeKind::Group { .. } | ShapeKind::Array(_) => return Err("containers have no outline of their own".into()),
        }))
    }
    /// Bounds in the parent's coordinates.
    pub fn bounds(&self, s: &Shape) -> Option<Rect> {
        self.bounds_with(s, Affine::IDENTITY, &self.vars)
    }
    pub fn bounds_with(&self, s: &Shape, m: Affine, vars: &VariableContext) -> Option<Rect> {
        let mut b = None;
        self.visit(s, m, vars, &mut |l| {
            if let Ok(p) = self.outline(l.shape, &l.vars) {
                b = union_bounds([b, p.transformed(l.transform).bounds()]);
            }
        });
        b
    }
    pub fn bounds_all<'b>(&self, it: impl IntoIterator<Item = &'b Shape>) -> Option<Rect> {
        union_bounds(it.into_iter().map(|s| self.bounds(s)))
    }
    /// Visit every leaf of a shape tree, expanding arrays.
    pub fn visit<'s>(&self, s: &'s Shape, m: Affine, vars: &VariableContext, f: &mut dyn FnMut(Leaf<'s>)) {
        let l = Leaf {
            shape: s,
            transform: m,
            vars: vars.clone(),
            root: s.id,
            group: None,
            instance: 0,
            priority: 0,
            cut_last: false,
            locked: false,
        };
        self.visit_in(l, f);
    }
    fn visit_in<'s>(&self, l: Leaf<'s>, f: &mut dyn FnMut(Leaf<'s>)) {
        let s = l.shape;
        let mut l = Leaf {
            transform: l.transform * s.transform,
            priority: l.priority + s.priority,
            cut_last: l.cut_last || s.cut_last,
            locked: l.locked || s.locked,
            ..l
        };
        match &s.kind {
            ShapeKind::Group { children } => {
                l.group = Some(s.id);
                for c in children.iter().filter(|c| c.visible) {
                    self.visit_in(Leaf { shape: c, ..l.clone() }, f);
                }
            }
            ShapeKind::Array(a) => {
                let places = self.array_transforms(a, &l.vars);
                for (i, t) in places {
                    let mut v = l.vars.clone();
                    v.offset += i as i64 * a.variable_step;
                    for c in a.source.iter().filter(|c| c.visible) {
                        self.visit_in(
                            Leaf {
                                shape: c,
                                transform: l.transform * t,
                                vars: v.clone(),
                                group: Some(s.id),
                                instance: l.instance * 100_000 + i as u64,
                                ..l.clone()
                            },
                            f,
                        );
                    }
                }
            }
            _ => f(l),
        }
    }
    /// Member index and transform of every array member that has not been removed.
    pub fn array_transforms(&self, a: &ArrayShape, vars: &VariableContext) -> Vec<(u32, Affine)> {
        let b = union_bounds(a.source.iter().map(|s| self.bounds_with(s, Affine::IDENTITY, vars))).unwrap_or(Rect::ZERO);
        let c = b.center().to_vec2();
        let about = |m: Affine| Affine::translate(c) * m * Affine::translate(-c);
        let mut out = vec![];
        match &a.layout {
            ArrayLayout::Grid(g) => {
                let (dx, dy) =
                    if g.center_spacing { (g.spacing_x, g.spacing_y) } else { (b.width() + g.spacing_x, b.height() + g.spacing_y) };
                let mut rng = Rng(g.seed);
                for r in 0..g.rows {
                    for k in 0..g.columns {
                        let i = r * g.columns + k;
                        // Drawn for removed members too, so that removing one does not move others.
                        let rot = (rng.next_f64() * 2.0 - 1.0) * g.random_rotation;
                        let sx = if g.reverse_x { -1.0 } else { 1.0 };
                        let sy = if g.reverse_y { -1.0 } else { 1.0 };
                        let x = k as f64 * dx * sx + if r % 2 == 1 { g.shift_x } else { 0.0 };
                        let y = r as f64 * dy * sy + if k % 2 == 1 { g.shift_y } else { 0.0 };
                        let fx = if g.mirror_x && k % 2 == 1 { -1.0 } else { 1.0 };
                        let fy = if g.mirror_y && r % 2 == 1 { -1.0 } else { 1.0 };
                        out.push((
                            i,
                            Affine::translate((x, y)) * about(Affine::rotate(rot.to_radians()) * Affine::scale_non_uniform(fx, fy)),
                        ));
                    }
                }
            }
            ArrayLayout::Circular { count, center, start_deg, sweep_deg, rotate } => {
                let n = if (sweep_deg.abs() - 360.0).abs() < 1e-9 { *count } else { count.saturating_sub(1).max(1) };
                for i in 0..*count {
                    let ang = (start_deg + sweep_deg * i as f64 / n as f64).to_radians();
                    let m = Affine::rotate_about(ang, *center);
                    let m = if *rotate { m } else { Affine::translate((m * b.center()).to_vec2() - c) };
                    out.push((i, m));
                }
            }
            ArrayLayout::AlongPath { path, count, rotate } => {
                if let Some(g) = path.contours.first() {
                    for (i, (p, ang)) in warp::along_path(g, *count as usize, *rotate).into_iter().enumerate() {
                        out.push((i as u32, Affine::translate(p.to_vec2()) * Affine::rotate(ang) * Affine::translate(-c)));
                    }
                }
            }
        }
        out.retain(|x| !a.removed.contains(&x.0));
        out
    }
    /// Replace an array by a plain group of independent shapes with resolved variable offsets.
    pub fn flatten_array(&self, s: &Shape) -> Result<Shape> {
        let ShapeKind::Array(a) = &s.kind else { return Err(DocumentError::Invalid("this is not an array".into())) };
        fn bump(s: &mut Shape, by: i64) {
            match &mut s.kind {
                ShapeKind::Text(t) => t.variable_offset += by,
                ShapeKind::Barcode(b) => b.variable_offset += by,
                _ => {}
            }
            if let Some(c) = s.children_mut() {
                c.iter_mut().for_each(|c| bump(Arc::make_mut(c), by));
            }
        }
        let mut children = vec![];
        for (i, m) in self.array_transforms(a, &self.vars) {
            for c in &a.source {
                let mut d = c.duplicate();
                d.transform = m * d.transform;
                bump(&mut d, i as i64 * a.variable_step);
                children.push(Arc::new(d));
            }
        }
        Ok(Shape { kind: ShapeKind::Group { children }, ..s.clone() })
    }
    /// Convert a leaf to a plain path, keeping the editable source as a backup.
    pub fn to_path(&self, s: &Shape) -> Result<Shape> {
        if s.is_raster() || s.is_container() {
            return Err(DocumentError::Invalid(format!("'{}' cannot be converted to a path", s.label())));
        }
        if matches!(s.kind, ShapeKind::Path { .. }) {
            return Ok(s.clone());
        }
        let p = self.outline(s, &self.vars).map_err(DocumentError::Invalid)?;
        Ok(Shape { kind: ShapeKind::Path { path: p }, backup: Some(Box::new(s.kind.clone())), ..s.clone() })
    }
}
