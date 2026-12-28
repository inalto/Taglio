//! Display cache: world-space outlines per top-level shape, rebuilt only where the document changed.
use lyon_tessellation as lyon;
use std::collections::HashMap;
use std::sync::Arc;
use taglio_document::geometry::{Affine, PathData, Point, Polyline, Rect, union_bounds};
use taglio_document::resolve::Resolver;
use taglio_document::*;

pub struct SceneLeaf {
    pub id: ShapeId,
    pub operation: Option<OperationId>,
    pub transform: Affine,
    pub path: Arc<PathData>,
    pub lines: Vec<Polyline>,
    pub bounds: Rect,
    /// Triangles for filled display, made on demand.
    pub fill: std::cell::OnceCell<(Vec<[f32; 2]>, Vec<u32>)>,
    pub raster: Option<ShapeKind>,
    pub locked: bool,
    /// Why the shape could not be resolved.
    pub error: Option<String>,
}
pub struct SceneShape {
    source: Arc<Shape>,
    vars: u64,
    pub leaves: Vec<SceneLeaf>,
    pub bounds: Option<Rect>,
}
#[derive(Default)]
pub struct Scene {
    shapes: HashMap<ShapeId, SceneShape>,
    revision: Option<(u64, u64)>,
}
impl Scene {
    pub fn clear(&mut self) {
        *self = Self::default();
    }
    /// `salt` changes when something outside the document (fonts, date) affects outlines.
    pub fn update(&mut self, p: &Project, revision: u64, salt: u64, r: &Resolver) {
        if self.revision == Some((revision, salt)) {
            return;
        }
        self.revision = Some((revision, salt));
        let vars = {
            use std::hash::{DefaultHasher, Hash, Hasher};
            let mut h = DefaultHasher::new();
            (salt, content_hash(&p.variables)).hash(&mut h);
            h.finish()
        };
        let mut old = std::mem::take(&mut self.shapes);
        for s in &p.shapes {
            let keep = old.remove(&s.id).filter(|o| Arc::ptr_eq(&o.source, s) && o.vars == vars);
            self.shapes.insert(s.id, keep.unwrap_or_else(|| Self::build(s, vars, r)));
        }
    }
    fn build(s: &Arc<Shape>, vars: u64, r: &Resolver) -> SceneShape {
        let mut leaves = vec![];
        r.visit(s, Affine::IDENTITY, &r.vars, &mut |l| {
            let (path, error) = match r.outline(l.shape, &l.vars) {
                Ok(p) => (Arc::new(p.transformed(l.transform)), None),
                // Keep a marker so that broken text stays selectable.
                Err(e) => (Arc::new(PathData::rect(Rect::new(0., 0., 20., 6.), 0.).transformed(l.transform)), Some(e)),
            };
            let lines = path.flatten(0.02);
            let bounds = path.bounds().unwrap_or(Rect::from_points(l.transform * Point::ZERO, l.transform * Point::ZERO));
            leaves.push(SceneLeaf {
                id: l.shape.id,
                operation: l.shape.operation,
                transform: l.transform,
                path,
                lines,
                bounds,
                fill: Default::default(),
                raster: l.shape.is_raster().then(|| l.shape.kind.clone()),
                locked: l.locked,
                error,
            });
        });
        SceneShape { source: s.clone(), vars, bounds: union_bounds(leaves.iter().map(|l| Some(l.bounds))), leaves }
    }
    pub fn get(&self, id: ShapeId) -> Option<&SceneShape> {
        self.shapes.get(&id)
    }
    pub fn bounds(&self, ids: impl IntoIterator<Item = ShapeId>) -> Option<Rect> {
        union_bounds(ids.into_iter().filter_map(|i| self.get(i)).map(|s| s.bounds))
    }
    /// Topmost shape at a point. Outlines win over the inside of filled shapes.
    pub fn hit(&self, p: &Project, q: Point, tol: f64, filled: impl Fn(Option<OperationId>) -> bool) -> Option<ShapeId> {
        let vis = |s: &&Arc<Shape>| s.visible && !s.locked;
        let near = |l: &SceneLeaf| l.bounds.inflate(tol, tol).contains(q);
        let edge = p.shapes.iter().rev().filter(vis).find(|s| {
            self.get(s.id).is_some_and(|x| {
                x.leaves.iter().any(|l| near(l) && l.lines.iter().any(|pl| pl.edges().any(|(a, b)| seg_dist(q, a, b) <= tol)))
            })
        });
        edge.or_else(|| {
            p.shapes.iter().rev().filter(vis).find(|s| {
                self.get(s.id).is_some_and(|x| {
                    x.leaves.iter().any(|l| near(l) && (l.raster.is_some() || filled(l.operation)) && l.path.contains(q, 0.05))
                })
            })
        })
        .map(|s| s.id)
    }
    /// Shapes inside (or, with `crossing`, touching) a rectangle.
    pub fn in_rect(&self, p: &Project, r: Rect, crossing: bool) -> Vec<ShapeId> {
        p.shapes
            .iter()
            .filter(|s| s.visible && !s.locked)
            .filter(|s| {
                let Some(b) = self.get(s.id).and_then(|x| x.bounds.map(|b| (b, x))) else { return false };
                let inside = b.0.x0 >= r.x0 && b.0.x1 <= r.x1 && b.0.y0 >= r.y0 && b.0.y1 <= r.y1;
                inside || (crossing && b.1.leaves.iter().any(|l| l.lines.iter().any(|pl| pl.edges().any(|(a, c)| seg_rect(a, c, r)))))
            })
            .map(|s| s.id)
            .collect()
    }
    /// Nodes, midpoints and centres near a point, for snapping.
    pub fn snap(&self, q: Point, tol: f64, skip: &Selection) -> Option<Point> {
        let mut best: Option<(f64, Point)> = None;
        let mut test = |p: Point| {
            let d = p.distance(q);
            if d <= tol && best.is_none_or(|b| d < b.0) {
                best = Some((d, p));
            }
        };
        for (id, s) in &self.shapes {
            if skip.contains(id) || !s.bounds.is_some_and(|b| b.inflate(tol, tol).contains(q)) {
                continue;
            }
            for l in s.leaves.iter().filter(|l| l.bounds.inflate(tol, tol).contains(q)) {
                test(l.bounds.center());
                for c in &l.path.contours {
                    c.nodes.iter().for_each(|n| test(n.p));
                    c.segments().for_each(|(a, s, b)| test(s.eval(a, b, 0.5)));
                }
            }
        }
        best.map(|b| b.1)
    }
}
impl SceneLeaf {
    pub fn triangles(&self) -> &(Vec<[f32; 2]>, Vec<u32>) {
        self.fill.get_or_init(|| {
            use lyon::path::Path;
            use lyon::{BuffersBuilder, FillOptions, FillTessellator, FillVertex, VertexBuffers, math::point};
            let mut b = Path::builder();
            // Relative to the bounds centre: f32 is not precise enough for far away artwork.
            let o = self.bounds.center();
            let f = |p: &Point| point((p.x - o.x) as f32, (p.y - o.y) as f32);
            for l in self.lines.iter().filter(|l| l.closed && l.pts.len() > 2) {
                b.begin(f(&l.pts[0]));
                l.pts[1..].iter().for_each(|p| {
                    b.line_to(f(p));
                });
                b.end(true);
            }
            let mut out: VertexBuffers<[f32; 2], u32> = VertexBuffers::new();
            let ok = FillTessellator::new().tessellate_path(
                &b.build(),
                &FillOptions::even_odd().with_tolerance(0.02),
                &mut BuffersBuilder::new(&mut out, |v: FillVertex| v.position().to_array()),
            );
            if ok.is_ok() { (out.vertices, out.indices) } else { (vec![], vec![]) }
        })
    }
}
pub fn seg_dist(q: Point, a: Point, b: Point) -> f64 {
    let d = b - a;
    let t = if d.hypot2() > 0.0 { ((q - a).dot(d) / d.hypot2()).clamp(0.0, 1.0) } else { 0.0 };
    q.distance(a + d * t)
}
fn seg_rect(a: Point, b: Point, r: Rect) -> bool {
    // Liang-Barsky clipping.
    let d = b - a;
    let (mut t0, mut t1) = (0.0f64, 1.0f64);
    for (p, q) in [(-d.x, a.x - r.x0), (d.x, r.x1 - a.x), (-d.y, a.y - r.y0), (d.y, r.y1 - a.y)] {
        if p == 0.0 {
            if q < 0.0 {
                return false;
            }
        } else if p < 0.0 {
            t0 = t0.max(q / p);
        } else {
            t1 = t1.min(q / p);
        }
    }
    t0 <= t1
}
