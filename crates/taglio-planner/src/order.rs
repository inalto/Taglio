//! Ordering of contours: containment constraints plus nearest / score-based selection.
use std::collections::BTreeMap;
use taglio_document::geometry::{Point, Polyline, Rect};

pub struct Candidate {
    pub outline: Polyline,
    pub bounds: Rect,
    pub start: Point,
    pub end: Point,
    pub closed: bool,
    /// The start point may be moved to any vertex.
    pub free_start: bool,
}
/// Nesting depth and direct parent of every closed contour.
pub fn containment(c: &[Candidate]) -> Vec<(u32, Option<usize>)> {
    let mut idx: Vec<usize> = (0..c.len()).collect();
    idx.sort_by(|&a, &b| c[a].bounds.x0.total_cmp(&c[b].bounds.x0).then(a.cmp(&b)));
    let mut parents: Vec<Vec<usize>> = vec![vec![]; c.len()];
    let mut active: Vec<usize> = vec![];
    for &i in &idx {
        let r = c[i].bounds;
        active.retain(|&j| c[j].bounds.x1 >= r.x0);
        for &j in &active {
            for (inner, outer) in [(i, j), (j, i)] {
                let (a, o) = (c[inner].bounds, c[outer].bounds);
                if c[outer].closed
                    && a.x0 >= o.x0
                    && a.x1 <= o.x1
                    && a.y0 >= o.y0
                    && a.y1 <= o.y1
                    && (a.area() < o.area() || !c[inner].closed)
                {
                    // Majority vote over three points: shared or touching boundaries stay stable.
                    let pts = &c[inner].outline.pts;
                    let n = pts.len();
                    let votes = [0, n / 3, 2 * n / 3]
                        .iter()
                        .filter(|&&k| {
                            let q = pts[k].midpoint(pts[(k + 1) % n]);
                            c[outer].outline.contains(q)
                        })
                        .count();
                    if votes >= 2 {
                        parents[inner].push(outer);
                    }
                }
            }
        }
        active.push(i);
    }
    (0..c.len())
        .map(|i| {
            let p = parents[i].iter().copied().min_by(|&a, &b| c[a].bounds.area().total_cmp(&c[b].bounds.area()).then(a.cmp(&b)));
            (parents[i].len() as u32, p)
        })
        .collect()
}
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Step {
    pub index: usize,
    pub reverse: bool,
    /// Point at which a closed contour should begin.
    pub start: Option<Point>,
}
pub struct Rules {
    pub inner_first: bool,
    pub nearest: bool,
    pub choose_start: bool,
    pub choose_direction: bool,
    pub heat: f64,
}
type Entry = (usize, Point, bool);
/// Uniform grid of entry points with removal.
struct Grid {
    cell: f64,
    map: BTreeMap<(i64, i64), Vec<Entry>>,
    lo: (i64, i64),
    hi: (i64, i64),
}
impl Grid {
    fn key(&self, p: Point) -> (i64, i64) {
        ((p.x / self.cell).floor() as i64, (p.y / self.cell).floor() as i64)
    }
    fn add(&mut self, i: usize, p: Point, rev: bool) {
        let k = self.key(p);
        self.lo = (self.lo.0.min(k.0), self.lo.1.min(k.1));
        self.hi = (self.hi.0.max(k.0), self.hi.1.max(k.1));
        self.map.entry(k).or_default().push((i, p, rev));
    }
    fn best(&self, from: Point, cost: impl Fn(usize, Point) -> f64) -> Option<(f64, usize, Point, bool)> {
        let k = self.key(from);
        let far = [(k.0 - self.lo.0).abs(), (k.0 - self.hi.0).abs(), (k.1 - self.lo.1).abs(), (k.1 - self.hi.1).abs()]
            .into_iter()
            .max()
            .unwrap_or(0);
        let mut best: Option<(f64, usize, Point, bool)> = None;
        for r in 0..=far {
            // Cost is never below the distance, so later rings cannot win any more.
            if best.is_some_and(|b| b.0 <= (r - 1).max(0) as f64 * self.cell) {
                break;
            }
            for dy in -r..=r {
                let step = if dy.abs() == r { 1 } else { (2 * r).max(1) };
                let mut dx = -r;
                while dx <= r {
                    for &(i, p, rev) in self.map.get(&(k.0 + dx, k.1 + dy)).into_iter().flatten() {
                        let c = cost(i, p);
                        if best.is_none_or(|b| c < b.0 || (c == b.0 && i < b.1)) {
                            best = Some((c, i, p, rev));
                        }
                    }
                    dx += step;
                }
            }
        }
        best
    }
}
pub fn order(c: &[Candidate], tree: &[(u32, Option<usize>)], rules: &Rules, mut pos: Point) -> Vec<Step> {
    let n = c.len();
    if !rules.nearest {
        let mut v: Vec<usize> = (0..n).collect();
        if rules.inner_first {
            v.sort_by_key(|&i| (std::cmp::Reverse(tree[i].0), i));
        }
        return v.into_iter().map(|index| Step { index, reverse: false, start: None }).collect();
    }
    let mut pending = vec![0u32; n];
    if rules.inner_first {
        tree.iter().filter_map(|t| t.1).for_each(|p| pending[p] += 1);
    }
    let area = c.iter().map(|x| x.bounds).reduce(|a, b| a.union(b)).unwrap_or(Rect::ZERO);
    let cell =
        ((area.width() * area.height()).max(1.0) / n.max(1) as f64).sqrt().max(area.width().max(area.height()) / 2000.0).max(0.01) * 1.5;
    let mut grid = Grid { cell, map: BTreeMap::new(), lo: (i64::MAX, i64::MAX), hi: (i64::MIN, i64::MIN) };
    let add = |g: &mut Grid, i: usize| {
        let k = &c[i];
        if k.closed && k.free_start && rules.choose_start {
            // Sample the vertices; long outlines do not need every single one.
            let step = (k.outline.pts.len() / 64).max(1);
            k.outline.pts.iter().step_by(step).for_each(|p| g.add(i, *p, false));
        } else {
            g.add(i, k.start, false);
            if !k.closed && k.free_start && rules.choose_direction {
                g.add(i, k.end, true);
            }
        }
    };
    (0..n).filter(|&i| pending[i] == 0).for_each(|i| add(&mut grid, i));
    let mut recent: Vec<Point> = vec![];
    let mut out = Vec::with_capacity(n);
    while out.len() < n {
        let score = |i: usize, p: Point| {
            let heat: f64 = recent.iter().map(|r| (1.0 - r.distance(c[i].bounds.center()) / 50.0).max(0.0)).sum();
            pos.distance(p) + rules.heat * heat * 50.0
        };
        let Some((_, i, p, rev)) = grid.best(pos, score) else { break };
        for q in c[i].outline.pts.iter().chain([&c[i].start, &c[i].end]) {
            let k = grid.key(*q);
            if let Some(v) = grid.map.get_mut(&k) {
                v.retain(|x| x.0 != i);
            }
        }
        out.push(Step { index: i, reverse: rev, start: (c[i].closed && rules.choose_start && c[i].free_start).then_some(p) });
        pos = if c[i].closed {
            p
        } else if rev {
            c[i].start
        } else {
            c[i].end
        };
        recent.push(c[i].bounds.center());
        if recent.len() > 3 {
            recent.remove(0);
        }
        if let Some(k) = tree[i].1.filter(|_| rules.inner_first) {
            pending[k] -= 1;
            if pending[k] == 0 {
                add(&mut grid, k);
            }
        }
    }
    out
}
