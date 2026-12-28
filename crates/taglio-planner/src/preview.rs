//! Timeline queries for the animated preview. Everything is derived from the plan itself.
use taglio_document::OperationId;
use taglio_document::geometry::{Point, Segment};
use taglio_document::plan::*;

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Playhead {
    pub time: f64,
    /// Move being executed; `moves.len()` when finished.
    pub index: usize,
    /// Fraction of that move already done.
    pub fraction: f64,
    pub position: Point,
    pub remaining: f64,
}
pub fn at_time(p: &ToolpathPlan, t: f64) -> Playhead {
    let total = p.times.last().copied().unwrap_or(0.0);
    let t = t.clamp(0.0, total);
    let i = p.times.partition_point(|x| *x < t);
    if i >= p.moves.len() {
        return Playhead {
            time: t,
            index: p.moves.len(),
            fraction: 0.0,
            position: p.moves.last().map_or(p.start, |m| m.to),
            remaining: 0.0,
        };
    }
    let t0 = if i == 0 { 0.0 } else { p.times[i - 1] };
    let f = if p.times[i] > t0 { (t - t0) / (p.times[i] - t0) } else { 1.0 };
    Playhead { time: t, index: i, fraction: f, position: point_on(p, i, f), remaining: total - t }
}
pub fn point_on(p: &ToolpathPlan, i: usize, f: f64) -> Point {
    let (a, m) = (p.from(i), &p.moves[i]);
    match m.kind {
        MoveKind::Cut { bulge, .. } if bulge != 0.0 => Segment::Arc { bulge }.eval(a, m.to, f),
        _ => a.lerp(m.to, f),
    }
}
/// Time at the end of the next / previous move, or of the next / previous block.
pub fn step(p: &ToolpathPlan, t: f64, forward: bool, by_block: bool) -> f64 {
    let end = |i: usize| p.times.get(i).copied().unwrap_or(0.0);
    let n = p.moves.len();
    if n == 0 {
        return 0.0;
    }
    if !by_block {
        return if forward {
            end(p.times.partition_point(|x| *x <= t + 1e-9).min(n - 1))
        } else {
            match p.times.partition_point(|x| *x < t - 1e-9) {
                0 => 0.0,
                i => end(i - 1),
            }
        };
    }
    let mut marks = vec![0.0];
    marks.extend((1..n).filter(|&i| p.moves[i].block != p.moves[i - 1].block).map(|i| end(i - 1)));
    marks.push(end(n - 1));
    if forward {
        marks.iter().copied().find(|m| *m > t + 1e-9).unwrap_or(end(n - 1))
    } else {
        marks.iter().rev().copied().find(|m| *m < t - 1e-9).unwrap_or(0.0)
    }
}
#[derive(Debug, Clone, PartialEq)]
pub struct OperationStats {
    pub operation: OperationId,
    pub name: String,
    pub layer: usize,
    pub passes: u32,
    pub cut_mm: f64,
    pub travel_mm: f64,
    pub seconds: f64,
}
pub fn per_operation(p: &ToolpathPlan) -> Vec<OperationStats> {
    let mut out: Vec<OperationStats> = vec![];
    let mut last = 0.0;
    for (i, m) in p.moves.iter().enumerate() {
        let b = &p.blocks[m.block as usize];
        let k = out.iter().position(|s| s.operation == b.operation && s.layer == b.layer).unwrap_or_else(|| {
            out.push(OperationStats {
                operation: b.operation,
                name: b.operation_name.clone(),
                layer: b.layer,
                passes: 0,
                cut_mm: 0.0,
                travel_mm: 0.0,
                seconds: 0.0,
            });
            out.len() - 1
        });
        let s = &mut out[k];
        s.passes = s.passes.max(b.pass + 1);
        let a = p.from(i);
        match m.kind {
            MoveKind::Cut { bulge, .. } => s.cut_mm += if bulge == 0.0 { a.distance(m.to) } else { Segment::Arc { bulge }.length(a, m.to) },
            MoveKind::Raster { .. } => s.cut_mm += a.distance(m.to),
            MoveKind::Dwell { .. } => {}
            _ => s.travel_mm += a.distance(m.to),
        }
        s.seconds += p.times[i] - last;
        last = p.times[i];
    }
    out
}
