//! Commands acting on the selected top-level shapes.
use crate::resolve::Resolver;
use crate::*;
use std::sync::Arc;
use taglio_geometry::boolean::{self, BoolOp, Join};
use taglio_geometry::{Affine, PathData, Point, Rect, edit, hygiene};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Align {
    Left,
    Right,
    Top,
    Bottom,
    CenterH,
    CenterV,
    Center,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Order {
    Forward,
    Backward,
    Front,
    Back,
}
const TOL: f64 = 0.01;

/// Selected, unlocked top-level indices. Fails when nothing can be changed.
fn targets(p: &Project, sel: &Selection, min: usize) -> Result<Vec<usize>> {
    let v: Vec<usize> = (0..p.shapes.len()).filter(|&i| sel.contains(&p.shapes[i].id)).collect();
    if v.is_empty() {
        return Err(DocumentError::NothingSelected);
    }
    if let Some(&i) = v.iter().find(|&&i| p.shapes[i].locked) {
        return Err(DocumentError::Locked(p.shapes[i].label().into()));
    }
    if v.len() < min { Err(DocumentError::NeedMore(min)) } else { Ok(v) }
}
/// Remove shapes at ascending indices, keeping their order.
fn take(p: &mut Project, t: &[usize]) -> Vec<Arc<Shape>> {
    let mut v: Vec<_> = t.iter().rev().map(|&i| p.shapes.remove(i)).collect();
    v.reverse();
    v
}
fn shift(p: &mut Project, i: usize, x: f64, y: f64) {
    let s = Arc::make_mut(&mut p.shapes[i]);
    s.transform = Affine::translate((x, y)) * s.transform;
}
/// World-space outline of all vector leaves of a shape.
pub fn world_path(r: &Resolver, s: &Shape) -> Result<PathData> {
    let mut out = PathData::default();
    let mut err = None;
    r.visit(s, Affine::IDENTITY, &r.vars, &mut |l| {
        if l.shape.is_raster() {
            err = Some(format!("'{}' is an image; this needs vector shapes", l.shape.label()));
        } else {
            match r.outline(l.shape, &l.vars) {
                Ok(p) => out.contours.extend(p.transformed(l.transform).contours),
                Err(e) => err = Some(e),
            }
        }
    });
    err.map_or(Ok(out), |e| Err(DocumentError::Invalid(e)))
}
fn first_operation(s: &Shape) -> Option<OperationId> {
    let mut o = None;
    s.walk(&mut |s| o = o.or(s.operation));
    o
}
impl Editor {
    pub fn transform_selection(&mut self, m: Affine, label: &str, key: Option<&str>) -> Result<()> {
        if !m.as_coeffs().iter().all(|v| v.is_finite()) || m.determinant().abs() < 1e-12 {
            return Err(DocumentError::Invalid("this would collapse the shape to nothing".into()));
        }
        self.edit_with(label, key, |p, sel| {
            for i in targets(p, sel, 1)? {
                let s = Arc::make_mut(&mut p.shapes[i]);
                s.transform = m * s.transform;
            }
            Ok(())
        })
    }
    pub fn selection_bounds(&self, r: &Resolver) -> Option<Rect> {
        r.bounds_all(self.selected())
    }
    /// Set position and size of the selection relative to an anchor.
    pub fn place(&mut self, r: &Resolver, anchor: Anchor, pos: Option<Point>, size: Option<(f64, f64)>, key: Option<&str>) -> Result<()> {
        let b = self.selection_bounds(r).ok_or(DocumentError::NothingSelected)?;
        let a = anchor.of(b);
        let mut m = Affine::IDENTITY;
        if let Some((w, h)) = size {
            if !(w > 0.0 && h > 0.0) {
                return Err(DocumentError::Invalid("width and height must be greater than zero".into()));
            }
            let f = |n: f64, o: f64| if o < 1e-9 { 1.0 } else { n / o };
            m = Affine::translate(a.to_vec2())
                * Affine::scale_non_uniform(f(w, b.width()), f(h, b.height()))
                * Affine::translate(-a.to_vec2());
        }
        if let Some(p) = pos {
            m = Affine::translate(p - a) * m;
        }
        self.transform_selection(m, "Move or resize", key)
    }
    /// Align to the last selected shape in draw order, or to the page.
    pub fn align(&mut self, r: &Resolver, how: Align, to_page: bool) -> Result<()> {
        self.edit("Align", |p, sel| {
            let t = targets(p, sel, if to_page { 1 } else { 2 })?;
            let bs: Vec<Rect> = t.iter().map(|&i| r.bounds(&p.shapes[i]).unwrap_or(Rect::ZERO)).collect();
            let a = if to_page { p.workspace_rect() } else { bs[bs.len() - 1] };
            for (&i, b) in t.iter().zip(&bs) {
                let (cx, cy) = (a.center().x - b.center().x, a.center().y - b.center().y);
                let (x, y) = match how {
                    Align::Left => (a.x0 - b.x0, 0.),
                    Align::Right => (a.x1 - b.x1, 0.),
                    Align::Top => (0., a.y1 - b.y1),
                    Align::Bottom => (0., a.y0 - b.y0),
                    Align::CenterH => (cx, 0.),
                    Align::CenterV => (0., cy),
                    Align::Center => (cx, cy),
                };
                shift(p, i, x, y);
            }
            Ok(())
        })
    }
    /// Move the selection as one block so that its anchor meets the same anchor of the page.
    pub fn move_to_page(&mut self, r: &Resolver, anchor: Anchor) -> Result<()> {
        let page = self.project().workspace_rect();
        self.place(r, anchor, Some(anchor.of(page)), None, None)
    }
    pub fn same_size(&mut self, r: &Resolver, width: bool) -> Result<()> {
        self.edit("Same size", |p, sel| {
            let t = targets(p, sel, 2)?;
            let bs: Vec<Rect> = t.iter().map(|&i| r.bounds(&p.shapes[i]).unwrap_or(Rect::ZERO)).collect();
            let a = bs[bs.len() - 1];
            for (&i, b) in t.iter().zip(&bs) {
                let f = if width { a.width() / b.width() } else { a.height() / b.height() };
                if !f.is_finite() || f <= 0.0 {
                    return Err(DocumentError::Invalid("a shape has no size in this direction".into()));
                }
                let c = b.center().to_vec2();
                let s = Arc::make_mut(&mut p.shapes[i]);
                s.transform = Affine::translate(c)
                    * if width { Affine::scale_non_uniform(f, 1.) } else { Affine::scale_non_uniform(1., f) }
                    * Affine::translate(-c)
                    * s.transform;
            }
            Ok(())
        })
    }
    /// Close all gaps along one axis.
    pub fn move_together(&mut self, r: &Resolver, horizontal: bool) -> Result<()> {
        self.along(r, horizontal, 2, "Move together", |v, _| {
            let mut pos = v[0].1;
            v.iter()
                .map(|x| {
                    let d = pos - x.1;
                    pos += x.2 - x.1;
                    d
                })
                .collect()
        })
    }
    /// Even spacing between centres (`centers`) or between edges.
    pub fn distribute(&mut self, r: &Resolver, horizontal: bool, centers: bool) -> Result<()> {
        self.along(r, horizontal, 3, "Distribute", |v, n| {
            let last = v[n - 1];
            if centers {
                let (a, b) = ((v[0].1 + v[0].2) / 2., (last.1 + last.2) / 2.);
                v.iter().enumerate().map(|(k, x)| a + (b - a) * k as f64 / (n - 1) as f64 - (x.1 + x.2) / 2.).collect()
            } else {
                let used: f64 = v.iter().map(|x| x.2 - x.1).sum();
                let end = v.iter().map(|x| x.2).fold(f64::MIN, f64::max);
                let gap = (end - v[0].1 - used) / (n - 1) as f64;
                let mut pos = v[0].1;
                v.iter()
                    .map(|x| {
                        let d = pos - x.1;
                        pos += x.2 - x.1 + gap;
                        d
                    })
                    .collect()
            }
        })
    }
    fn along(
        &mut self,
        r: &Resolver,
        horizontal: bool,
        min: usize,
        label: &str,
        f: impl Fn(&[(usize, f64, f64)], usize) -> Vec<f64>,
    ) -> Result<()> {
        self.edit(label, |p, sel| {
            let mut v: Vec<(usize, f64, f64)> = targets(p, sel, min)?
                .into_iter()
                .map(|i| {
                    let b = r.bounds(&p.shapes[i]).unwrap_or(Rect::ZERO);
                    if horizontal { (i, b.x0, b.x1) } else { (i, b.y0, b.y1) }
                })
                .collect();
            v.sort_by(|a, b| (a.1 + a.2).total_cmp(&(b.1 + b.2)).then(a.0.cmp(&b.0)));
            let d = f(&v, v.len());
            for (x, d) in v.iter().zip(d) {
                if horizontal { shift(p, x.0, d, 0.) } else { shift(p, x.0, 0., d) }
            }
            Ok(())
        })
    }
    pub fn group(&mut self) -> Result<ShapeId> {
        self.edit("Group", |p, sel| {
            let t = targets(p, sel, 1)?;
            let at = t[t.len() - 1] + 1 - t.len();
            let children: Vec<Arc<Shape>> = take(p, &t);
            let g = Shape::new(ShapeKind::Group { children }, None);
            let id = g.id;
            p.shapes.insert(at, Arc::new(g));
            *sel = [id].into();
            Ok(id)
        })
    }
    pub fn ungroup(&mut self) -> Result<usize> {
        self.edit("Ungroup", |p, sel| {
            let mut n = 0;
            for i in targets(p, sel, 1)?.into_iter().rev() {
                if let ShapeKind::Group { children } = &p.shapes[i].kind {
                    let g = p.shapes[i].clone();
                    let kids: Vec<Arc<Shape>> = children
                        .iter()
                        .map(|c| {
                            let mut c = (**c).clone();
                            c.transform = g.transform * c.transform;
                            c.priority += g.priority;
                            c.cut_last |= g.cut_last;
                            Arc::new(c)
                        })
                        .collect();
                    sel.remove(&g.id);
                    sel.extend(kids.iter().map(|k| k.id));
                    p.shapes.splice(i..=i, kids);
                    n += 1;
                }
            }
            if n == 0 { Err(DocumentError::Invalid("no group is selected".into())) } else { Ok(n) }
        })
    }
    /// Group every outer shape with the shapes that lie completely inside it.
    pub fn auto_group(&mut self, r: &Resolver) -> Result<usize> {
        self.edit("Auto-group", |p, sel| {
            let t = targets(p, sel, 1)?;
            let paths: Vec<Option<PathData>> = t.iter().map(|&i| world_path(r, &p.shapes[i]).ok()).collect();
            let bounds: Vec<Rect> = t.iter().map(|&i| r.bounds(&p.shapes[i]).unwrap_or(Rect::ZERO)).collect();
            let inside = |a: usize, b: usize| {
                let (x, y) = (bounds[a], bounds[b]);
                a != b
                    && x.x0 >= y.x0
                    && x.y0 >= y.y0
                    && x.x1 <= y.x1
                    && x.y1 <= y.y1
                    && x.area() < y.area()
                    && paths[b].as_ref().is_some_and(|q| {
                        let probe = paths[a].as_ref().and_then(|p| p.contours.first()?.start()).unwrap_or(x.center());
                        q.contours.iter().any(|c| c.closed && c.flatten(TOL).contains(probe))
                    })
            };
            // The outermost container owns everything below it.
            let owner: Vec<Option<usize>> = (0..t.len())
                .map(|a| (0..t.len()).filter(|&b| inside(a, b)).max_by(|&x, &y| bounds[x].area().total_cmp(&bounds[y].area())))
                .collect();
            let mut groups = 0;
            let mut remove = vec![];
            for b in 0..t.len() {
                let kids: Vec<usize> = (0..t.len()).filter(|&a| owner[a] == Some(b)).collect();
                if owner[b].is_none() && !kids.is_empty() {
                    let mut children = vec![p.shapes[t[b]].clone()];
                    children.extend(kids.iter().map(|&k| p.shapes[t[k]].clone()));
                    children.iter().for_each(|c| {
                        sel.remove(&c.id);
                    });
                    let g = Shape::new(ShapeKind::Group { children }, None);
                    sel.insert(g.id);
                    p.shapes[t[b]] = Arc::new(g);
                    remove.extend(kids.iter().map(|&k| t[k]));
                    groups += 1;
                }
            }
            remove.sort_unstable();
            remove.into_iter().rev().for_each(|i| {
                p.shapes.remove(i);
            });
            Ok(groups)
        })
    }
    pub fn reorder(&mut self, how: Order) -> Result<()> {
        self.edit("Change draw order", |p, sel| {
            let t = targets(p, sel, 1)?;
            let n = p.shapes.len();
            let chosen = |s: &Arc<Shape>| sel.contains(&s.id);
            match how {
                Order::Front => p.shapes.sort_by_key(chosen),
                Order::Back => p.shapes.sort_by_key(|s| !chosen(s)),
                Order::Forward => t.iter().rev().for_each(|&i| {
                    if i + 1 < n && !chosen(&p.shapes[i + 1]) {
                        p.shapes.swap(i, i + 1)
                    }
                }),
                Order::Backward => t.iter().for_each(|&i| {
                    if i > 0 && !chosen(&p.shapes[i - 1]) {
                        p.shapes.swap(i, i - 1)
                    }
                }),
            }
            Ok(())
        })
    }
    fn replace_with(&mut self, label: &str, f: impl FnOnce(&Project, &[usize]) -> Result<Vec<Shape>>, min: usize) -> Result<()> {
        self.edit(label, |p, sel| {
            let t = targets(p, sel, min)?;
            let new = f(p, &t)?;
            let at = t[0];
            t.iter().rev().for_each(|&i| {
                p.shapes.remove(i);
            });
            *sel = new.iter().map(|s| s.id).collect();
            let at = at.min(p.shapes.len());
            p.shapes.splice(at..at, new.into_iter().map(Arc::new));
            Ok(())
        })
    }
    /// Boolean operation. The topmost selected shape is the second operand.
    pub fn boolean(&mut self, r: &Resolver, op: BoolOp) -> Result<()> {
        self.replace_with(
            "Boolean",
            |p, t| {
                let paths = t.iter().map(|&i| world_path(r, &p.shapes[i])).collect::<Result<Vec<_>>>()?;
                let mut acc = paths[0].clone();
                for q in &paths[1..] {
                    acc = boolean::boolean(&acc, q, op, TOL)?;
                }
                Ok(vec![Shape::path(acc, first_operation(&p.shapes[t[0]]))])
            },
            2,
        )
    }
    pub fn weld(&mut self, r: &Resolver) -> Result<()> {
        self.replace_with(
            "Weld",
            |p, t| {
                let paths = t.iter().map(|&i| world_path(r, &p.shapes[i])).collect::<Result<Vec<_>>>()?;
                Ok(vec![Shape::path(boolean::weld(&paths, TOL)?, first_operation(&p.shapes[t[0]]))])
            },
            1,
        )
    }
    /// Split the other shapes along the topmost one: the inside and outside parts both remain.
    pub fn cut_with_top(&mut self, r: &Resolver) -> Result<()> {
        self.replace_with(
            "Cut with top shape",
            |p, t| {
                let (cut, rest) = t.split_last().ok_or(DocumentError::NothingSelected)?;
                let knife = world_path(r, &p.shapes[*cut])?;
                let mut out = vec![];
                for &i in rest {
                    let q = world_path(r, &p.shapes[i])?;
                    for op in [BoolOp::Subtract, BoolOp::Intersect] {
                        match boolean::boolean(&q, &knife, op, TOL) {
                            Ok(x) => out.push(Shape::path(x, first_operation(&p.shapes[i]))),
                            Err(taglio_geometry::GeometryError::Empty) => {}
                            Err(e) => return Err(e.into()),
                        }
                    }
                }
                if out.is_empty() { Err(taglio_geometry::GeometryError::Empty.into()) } else { Ok(out) }
            },
            2,
        )
    }
    /// Add offset copies of the selection. Open paths get an outline on both sides.
    pub fn offset(&mut self, r: &Resolver, distance: f64, join: Join, delete_source: bool) -> Result<()> {
        self.edit("Offset", |p, sel| {
            let mut new = vec![];
            for i in targets(p, sel, 1)? {
                let w = world_path(r, &p.shapes[i])?;
                let q = if w.open_count() > 0 {
                    boolean::stroke(&w, distance.abs(), join, TOL)?
                } else {
                    boolean::offset(&w, distance, join, TOL)?
                };
                new.push(Arc::new(Shape::path(q, first_operation(&p.shapes[i]))));
            }
            if delete_source {
                p.shapes.retain(|s| !sel.contains(&s.id));
            }
            *sel = new.iter().map(|s| s.id).collect();
            p.shapes.extend(new);
            Ok(())
        })
    }
    /// Convert the selection (including group members) to paths, keeping the editable source.
    pub fn convert_to_paths(&mut self, r: &Resolver) -> Result<()> {
        fn go(r: &Resolver, s: &mut Arc<Shape>) -> Result<()> {
            if matches!(s.kind, ShapeKind::Array(_)) {
                *s = Arc::new(r.flatten_array(s)?);
            }
            let m = Arc::make_mut(s);
            if let Some(c) = m.children_mut() {
                return c.iter_mut().try_for_each(|c| go(r, c));
            }
            if !m.is_raster() {
                *m = r.to_path(m)?;
            }
            Ok(())
        }
        self.edit("Convert to path", |p, sel| targets(p, sel, 1)?.into_iter().try_for_each(|i| go(r, &mut p.shapes[i])))
    }
    /// Apply a function to every selected path in local coordinates.
    pub fn edit_paths<T>(&mut self, label: &str, mut f: impl FnMut(&mut PathData) -> Result<T>) -> Result<Vec<T>> {
        self.edit(label, |p, sel| {
            let mut out = vec![];
            for i in targets(p, sel, 1)? {
                let s = Arc::make_mut(&mut p.shapes[i]);
                let l = s.label().to_owned();
                let ShapeKind::Path { path } = &mut s.kind else {
                    return Err(DocumentError::Invalid(format!("'{l}' is not a path; convert it first")));
                };
                out.push(f(Arc::make_mut(path))?);
            }
            Ok(out)
        })
    }
    /// Join touching open paths of the selection into as few shapes as possible.
    pub fn join_paths(&mut self, r: &Resolver, tol: f64) -> Result<usize> {
        let mut joins = 0;
        self.replace_with(
            "Join paths",
            |p, t| {
                let mut all = PathData::default();
                for &i in t {
                    all.contours.extend(world_path(r, &p.shapes[i])?.contours);
                }
                joins = hygiene::auto_join(&mut all, tol);
                let op = first_operation(&p.shapes[t[0]]);
                Ok(all.contours.into_iter().map(|c| Shape::path(PathData { contours: vec![c] }, op)).collect())
            },
            1,
        )?;
        Ok(joins)
    }
    pub fn break_apart(&mut self, r: &Resolver) -> Result<()> {
        self.replace_with(
            "Break apart",
            |p, t| {
                let mut out = vec![];
                for &i in t {
                    let op = first_operation(&p.shapes[i]);
                    let e = edit::explode(&world_path(r, &p.shapes[i])?);
                    out.extend(e.contours.into_iter().map(|c| Shape::path(PathData { contours: vec![c] }, op)));
                }
                Ok(out)
            },
            1,
        )
    }
    /// Delete duplicate leaves in the whole document; returns how many were removed.
    pub fn delete_duplicates(&mut self, r: &Resolver, tol: f64) -> Result<usize> {
        self.edit("Delete duplicates", |p, _| {
            let paths: Vec<Option<PathData>> = p.shapes.iter().map(|s| world_path(r, s).ok()).collect();
            let mut keep: Vec<usize> = vec![];
            let mut drop = vec![];
            for i in 0..p.shapes.len() {
                let same = |j: usize| match (&paths[i], &paths[j]) {
                    (Some(a), Some(b)) => a.contours.len() == b.contours.len() && first_operation(&p.shapes[i]) == first_operation(&p.shapes[j])
                        && a.contours.iter().zip(&b.contours).all(|(x, y)| hygiene::same_contour(x, y, tol)),
                    _ => false,
                };
                if keep.iter().any(|&j| {
                    let (a, b) = (paths[i].as_ref().and_then(|p| p.bounds()), paths[j].as_ref().and_then(|p| p.bounds()));
                    matches!((a, b), (Some(a), Some(b)) if (a.x0 - b.x0).abs() <= tol && (a.y0 - b.y0).abs() <= tol && (a.x1 - b.x1).abs() <= tol && (a.y1 - b.y1).abs() <= tol) && same(j)
                }) {
                    drop.push(i);
                } else {
                    keep.push(i);
                }
            }
            drop.iter().rev().for_each(|&i| { p.shapes.remove(i); });
            Ok(drop.len())
        })
    }
    /// Turn the selection into an array.
    pub fn make_array(&mut self, layout: ArrayLayout, variable_step: i64) -> Result<ShapeId> {
        self.edit("Create array", |p, sel| {
            let t = targets(p, sel, 1)?;
            let at = t[t.len() - 1] + 1 - t.len();
            let source: Vec<Arc<Shape>> = take(p, &t);
            let s = Shape::new(ShapeKind::Array(ArrayShape { source, layout, removed: vec![], variable_step }), None);
            let id = s.id;
            p.shapes.insert(at, Arc::new(s));
            *sel = [id].into();
            Ok(id)
        })
    }
    /// Copies of the first selected shape along the topmost selected path.
    pub fn copy_along_path(&mut self, r: &Resolver, count: u32, rotate: bool) -> Result<ShapeId> {
        let mut id = None;
        self.replace_with(
            "Copy along path",
            |p, t| {
                if t.len() != 2 {
                    return Err(DocumentError::Invalid("select one shape and one guide path".into()));
                }
                let path = world_path(r, &p.shapes[t[1]])?;
                let a = Shape::new(
                    ShapeKind::Array(ArrayShape {
                        source: vec![p.shapes[t[0]].clone()],
                        layout: ArrayLayout::AlongPath { path, count, rotate },
                        removed: vec![],
                        variable_step: 0,
                    }),
                    None,
                );
                id = Some(a.id);
                Ok(vec![a, (*p.shapes[t[1]]).clone()])
            },
            2,
        )?;
        id.ok_or(DocumentError::NoSuchShape)
    }
    /// Dissolve an array back into its source shapes.
    pub fn exit_array(&mut self) -> Result<()> {
        self.edit("Exit array", |p, sel| {
            let t = targets(p, sel, 1)?;
            for i in t.into_iter().rev() {
                let s = p.shapes[i].clone();
                if let ShapeKind::Array(a) = &s.kind {
                    let kids: Vec<_> = a
                        .source
                        .iter()
                        .map(|c| {
                            let mut c = (**c).clone();
                            c.transform = s.transform * c.transform;
                            Arc::new(c)
                        })
                        .collect();
                    sel.remove(&s.id);
                    sel.extend(kids.iter().map(|k| k.id));
                    p.shapes.splice(i..=i, kids);
                }
            }
            Ok(())
        })
    }
    pub fn flatten_arrays(&mut self, r: &Resolver) -> Result<()> {
        self.edit("Flatten array", |p, sel| {
            for i in targets(p, sel, 1)? {
                if matches!(p.shapes[i].kind, ShapeKind::Array(_)) {
                    p.shapes[i] = Arc::new(r.flatten_array(&p.shapes[i])?);
                }
            }
            Ok(())
        })
    }
    pub fn assign_operation(&mut self, op: OperationId) -> Result<()> {
        self.edit("Assign operation", |p, sel| {
            p.operation(op).ok_or(DocumentError::NoSuchOperation)?;
            targets(p, sel, 1)?.into_iter().for_each(|i| Arc::make_mut(&mut p.shapes[i]).set_operation(Some(op)));
            Ok(())
        })
    }
    // --- selection queries -------------------------------------------------------------------
    pub fn select_operation(&mut self, op: OperationId) {
        self.select_where(|s| {
            let mut hit = false;
            s.walk(&mut |x| hit |= x.operation == Some(op));
            hit
        });
    }
    pub fn select_open_fills(&mut self, r: &Resolver) {
        let p = self.project().clone();
        self.select_where(|s| {
            let mut hit = false;
            r.visit(s, Affine::IDENTITY, &r.vars, &mut |l| {
                let fills = l.shape.operation.and_then(|o| p.operation(o)).is_some_and(Operation::fills);
                hit |= fills && !l.shape.is_raster() && r.outline(l.shape, &l.vars).is_ok_and(|o| o.open_count() > 0);
            });
            hit
        });
    }
    /// Shapes lying completely inside the bounds of the current selection's outlines.
    pub fn select_contained(&mut self, r: &Resolver) {
        let hosts: Vec<PathData> = self.selected().iter().filter_map(|s| world_path(r, s).ok()).collect();
        let cur = self.selection().clone();
        self.select_where(|s| {
            !cur.contains(&s.id)
                && world_path(r, s).is_ok_and(|w| {
                    hosts.iter().any(|h| !w.is_empty() && w.flatten(0.1).iter().flat_map(|l| &l.pts).all(|q| h.contains(*q, 0.05)))
                })
        });
    }
    pub fn select_smaller(&mut self, r: &Resolver) -> Result<()> {
        let b = self.selection_bounds(r).ok_or(DocumentError::NothingSelected)?;
        self.select_where(|s| r.bounds(s).is_some_and(|x| x.width() <= b.width() + 1e-9 && x.height() <= b.height() + 1e-9));
        Ok(())
    }
    fn select_where(&mut self, f: impl Fn(&Shape) -> bool) {
        let s = self.project().shapes.iter().filter(|s| s.visible && !s.locked && f(s)).map(|s| s.id).collect();
        self.select(s);
    }
}
