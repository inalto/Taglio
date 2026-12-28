//! Time estimate from a trapezoidal motion model with look-ahead. Always an estimate: real
//! controllers add communication and firmware effects.
use taglio_document::device::MotionLimits;
use taglio_document::geometry::{Point, Segment, Vec2};
use taglio_document::plan::*;

/// Path deviation used for the cornering speed, in millimetres.
const JUNCTION_DEVIATION: f64 = 0.01;

/// End time of every move, and totals.
pub fn estimate(start: Point, moves: &[Move], blocks: &[Block], lim: &MotionLimits) -> (Vec<f64>, PlanStats) {
    let acc = lim.acceleration.max(1.0);
    let n = moves.len();
    let mut len = vec![0.0; n];
    let mut vmax = vec![0.0; n];
    let mut dirs = vec![(Vec2::ZERO, Vec2::ZERO); n];
    let mut from = start;
    for (i, m) in moves.iter().enumerate() {
        let seg = match m.kind {
            MoveKind::Cut { bulge, .. } if bulge != 0.0 => Segment::Arc { bulge },
            _ => Segment::Line,
        };
        len[i] = if matches!(m.kind, MoveKind::Dwell { .. }) { 0.0 } else { seg.length(from, m.to) };
        let d = (m.to - from).normalize();
        let d = if d.x.is_finite() { d } else { Vec2::ZERO };
        dirs[i] = if seg == Segment::Line { (d, d) } else { (seg.tangent(from, m.to, 0.0), seg.tangent(from, m.to, 1.0)) };
        let want = if matches!(m.kind, MoveKind::Rapid) {
            lim.rapid_speed
        } else {
            blocks.get(m.block as usize).map_or(lim.rapid_speed, |b| b.speed)
        };
        // Per-axis limits along the direction of travel.
        let ax = if d.x.abs() > 1e-9 { lim.max_speed_x / d.x.abs() } else { f64::MAX };
        let ay = if d.y.abs() > 1e-9 { lim.max_speed_y / d.y.abs() } else { f64::MAX };
        vmax[i] = want.min(ax).min(ay).max(0.01);
        from = m.to;
    }
    // Entry speed of move i; the chain starts and ends at rest.
    let mut entry = vec![0.0; n + 1];
    for i in 1..n {
        if len[i] < 1e-12 || len[i - 1] < 1e-12 {
            continue;
        }
        let cos = dirs[i - 1].1.dot(dirs[i].0).clamp(-1.0, 1.0);
        let limit = vmax[i].min(vmax[i - 1]);
        entry[i] = if cos > 0.999_999 {
            limit
        } else {
            // Speed on an arc that cuts the corner by the allowed deviation.
            let s = ((1.0 + cos) / 2.0).sqrt();
            if s >= 1.0 { limit } else { (acc * JUNCTION_DEVIATION * s / (1.0 - s)).sqrt().min(limit) }
        };
    }
    for i in (0..n).rev() {
        entry[i] = f64::min(entry[i], (entry[i + 1] * entry[i + 1] + 2.0 * acc * len[i]).sqrt());
    }
    for i in 0..n {
        entry[i + 1] = f64::min(entry[i + 1], (entry[i] * entry[i] + 2.0 * acc * len[i]).sqrt());
    }
    let mut st = PlanStats::default();
    let mut t = 0.0;
    let times = (0..n)
        .map(|i| {
            let (v0, v1, v, l) = (entry[i], entry[i + 1], vmax[i], len[i]);
            let dt = match moves[i].kind {
                MoveKind::Dwell { millis, .. } => millis / 1000.0,
                _ if l < 1e-12 => 0.0,
                _ => {
                    let peak = ((2.0 * acc * l + v0 * v0 + v1 * v1) / 2.0).sqrt().min(v);
                    let ramp = ((peak * peak - v0 * v0) + (peak * peak - v1 * v1)) / (2.0 * acc);
                    (2.0 * peak - v0 - v1).max(0.0) / acc + (l - ramp).max(0.0) / peak
                }
            };
            match moves[i].kind {
                MoveKind::Rapid | MoveKind::Coast => {
                    st.rapid_mm += l;
                    st.rapid_s += dt
                }
                MoveKind::Cut { .. } => {
                    st.cut_mm += l;
                    st.cut_s += dt
                }
                MoveKind::Raster { .. } => {
                    st.engrave_mm += l;
                    st.engrave_s += dt
                }
                MoveKind::Dwell { .. } => st.dwell_s += dt,
            }
            t += dt;
            t
        })
        .collect();
    (times, st)
}
