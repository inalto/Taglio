//! Laser G-code back to paths. One operation is made for every combination of power and feed.
use crate::build::{Builder, OpKind};
use crate::pen::{Pen, arc_by_center};
use crate::*;
use std::collections::BTreeMap;
use taglio_document::{OperationId, PALETTE, ProcessMode};
use taglio_geometry::units::{MmPerSec, Percent};
use taglio_geometry::{PathData, Point, Vec2};

pub struct Gcode;
impl Translator for Gcode {
    fn info(&self) -> FormatInfo {
        FormatInfo {
            id: "gcode",
            name: "G-code",
            extensions: &["gcode", "nc", "gc", "ngc", "tap", "cnc"],
            read: Support::Partial("G0-G3 moves in the XY plane with M3/M4/M5 and S power"),
            write: Support::Unsupported("G-code depends on the machine. Use \"Save job\", which applies the device settings"),
            geometry: "lines and arcs are exact",
            text: "none",
            images: "engraved images come back as single lines",
            colors: "one palette colour per power and feed",
            units: "G20/G21",
        }
    }
    fn detect(&self, b: &[u8]) -> Match {
        let head = String::from_utf8_lossy(&b[..b.len().min(4096)]).to_uppercase();
        let mut score = 0;
        for l in head.lines().map(str::trim) {
            let mut c = l.trim_start_matches('N').trim_start_matches(|c: char| c.is_ascii_digit() || c == ' ').chars();
            match (c.next(), c.next()) {
                (Some('G' | 'M'), Some('0'..='9')) => score += 1,
                (None | Some(';' | '(' | '%'), _) | (Some('X' | 'Y' | 'S' | 'F'), Some('0'..='9' | '-' | '.')) => {}
                _ => score -= 3,
            }
        }
        if score >= 3 { Match::Maybe } else { Match::No }
    }
    fn import(&self, bytes: &[u8], o: &ImportOptions, progress: &mut Progress<'_>) -> Result<Imported> {
        import(bytes, o, progress)
    }
    fn export(&self, _: &Project, _: &Resolver<'_>, _: &ExportOptions, _: &mut Progress<'_>) -> Result<Exported> {
        Err(unsupported::refuse_write(&self.info()))
    }
}

/// Remove `;` and `( )` comments and spaces, and make everything upper case.
fn clean(line: &str) -> String {
    let (mut out, mut depth) = (String::new(), 0);
    for c in line.chars() {
        match c {
            ';' if depth == 0 => break,
            '(' => depth += 1,
            ')' => depth = 0,
            _ if depth > 0 || c.is_whitespace() => {}
            c => out.push(c.to_ascii_uppercase()),
        }
    }
    out
}
fn words(s: &str) -> Option<Vec<(char, f64)>> {
    let mut v = vec![];
    let mut rest = s;
    while let Some(c) = rest.chars().next() {
        let tail = &rest[c.len_utf8()..];
        let n = tail.find(|c: char| !(c.is_ascii_digit() || matches!(c, '.' | '-' | '+'))).unwrap_or(tail.len());
        let num = tail[..n].parse::<f64>().ok().filter(|v| v.is_finite());
        match num {
            Some(x) if c.is_ascii_alphabetic() => v.push((c, x)),
            _ => return None,
        }
        rest = &tail[n..];
    }
    Some(v)
}

/// Warnings that name the first lines they apply to.
#[derive(Default)]
struct Notes(BTreeMap<String, (usize, Vec<usize>)>);
impl Notes {
    fn add(&mut self, what: String, line: usize) {
        if self.0.len() > 200 && !self.0.contains_key(&what) {
            return;
        }
        let e = self.0.entry(what).or_default();
        e.0 += 1;
        if e.1.len() < 5 {
            e.1.push(line);
        }
    }
}

fn import(bytes: &[u8], o: &ImportOptions, progress: &mut Progress<'_>) -> Result<Imported> {
    let text = crate::build::decode_text(bytes);
    let total = text.lines().count().max(1);
    let mut b = Builder::new();
    let mut notes = Notes::default();
    let mut pen = Pen::default();
    // Paths by (power in 1/1000 %, feed in 1/1000 mm/min), in order of first use.
    let mut out: Vec<((u64, u64), Vec<PathData>)> = vec![];
    let mut current: Option<(u64, u64)> = None;
    let mut pos = Point::ZERO;
    let (mut unit, mut absolute, mut centers_absolute, mut motion) = (1.0, true, false, 0);
    let (mut on, mut ever_on, mut dynamic, mut s, mut feed) = (false, false, false, 0.0, 0.0);
    let (mut moves, mut understood) = (0usize, 0usize);
    // Only looked for when the program never switches the laser on.
    let laser_words = text.lines().any(|l| words(&clean(l)).is_some_and(|w| w.iter().any(|w| w.0 == 'M' && (w.1 == 3.0 || w.1 == 4.0))));

    fn flush(pen: &mut Pen, key: Option<(u64, u64)>, out: &mut Vec<((u64, u64), Vec<PathData>)>) {
        let mut p = std::mem::take(pen).finish();
        for c in &mut p.contours {
            let n = c.nodes.len();
            if n > 2 && c.nodes[0].p.distance(c.nodes[n - 1].p) < 1e-4 {
                c.nodes.pop();
                c.closed = true;
            }
        }
        let Some(key) = key.filter(|_| !p.is_empty()) else { return };
        match out.iter_mut().find(|e| e.0 == key) {
            Some(e) => e.1.push(p),
            None => out.push((key, vec![p])),
        }
    }

    'lines: for (n, raw) in text.lines().enumerate() {
        let line = n + 1;
        if n % 512 == 0 {
            tick(progress, 0.9 * n as f64 / total as f64)?;
        }
        let l = clean(raw);
        if l.is_empty() || l.starts_with('%') || l.starts_with('$') {
            if l.starts_with('$') {
                notes.add("controller settings ($) were ignored".into(), line);
            }
            continue;
        }
        let w = match words(&l) {
            Some(w) => w,
            None => {
                let start: String = raw.trim().chars().take(30).collect();
                notes.add(format!("'{start}' was not understood and the line was skipped"), line);
                continue;
            }
        };
        understood += 1;
        let (mut x, mut y, mut i, mut j, mut r) = (None, None, None, None, None);
        let mut shift = false;
        let mut dwell = false;
        for &(c, v) in &w {
            let code = (v * 10.0).round() as i64;
            match (c, code) {
                ('G', 0 | 10 | 20 | 30) => motion = code / 10,
                ('G', 200) => unit = 25.4,
                ('G', 210) => unit = 1.0,
                ('G', 900) => absolute = true,
                ('G', 910) => absolute = false,
                ('G', 901) => centers_absolute = true,
                ('G', 911) => centers_absolute = false,
                // XY plane, no compensation, workspace 1, feed per minute: the assumed state.
                ('G', 170 | 400 | 490 | 540 | 800 | 940) => {}
                ('G', 40) => dwell = true,
                // Homing and machine coordinates: the words are not a position of the drawing.
                ('G', 100 | 280 | 300 | 530) => {
                    notes.add(format!("G{} (machine position) was ignored", code / 10), line);
                    dwell = true;
                }
                ('G', 920) => shift = true,
                ('G', 180 | 190) => {
                    return Err(IoError::Unsupported {
                        format: format!("G{} in line {line}", code / 10),
                        reason: "only programs in the XY plane can be imported".into(),
                    });
                }
                ('M', 30 | 40) => {
                    on = true;
                    ever_on = true;
                    dynamic |= code == 40;
                }
                ('M', 50) => on = false,
                ('M', 20 | 300) => {
                    break 'lines;
                }
                ('M', 0 | 10 | 70 | 80 | 90) => {}
                ('F', _) if v > 0.0 => feed = v * unit,
                ('S', _) if v >= 0.0 => s = v,
                ('X', _) => x = Some(v * unit),
                ('Y', _) => y = Some(v * unit),
                ('I', _) => i = Some(v * unit),
                ('J', _) => j = Some(v * unit),
                ('R', _) => r = Some(v * unit),
                ('N' | 'O' | 'T' | 'P', _) => {}
                ('Z' | 'A' | 'B' | 'C' | 'U' | 'V' | 'E' | 'K', _) => notes.add(format!("movement of axis {c} was ignored"), line),
                _ => notes.add(format!("{c}{v} is not supported and was ignored"), line),
            }
        }
        if dwell {
            continue;
        }
        if shift {
            // Keep drawing in one coordinate system: G92 would move everything after it.
            notes.add("G92 changes the origin; it was ignored, so later parts may be displaced".into(), line);
            continue;
        }
        if x.is_none() && y.is_none() && !(motion >= 2 && (i.is_some() || j.is_some())) {
            continue;
        }
        let to =
            if absolute { Point::new(x.unwrap_or(pos.x), y.unwrap_or(pos.y)) } else { pos + Vec2::new(x.unwrap_or(0.0), y.unwrap_or(0.0)) };
        let from = pos;
        pos = to;
        let burning = motion > 0 && if laser_words { on && s > 0.0 } else { true };
        if !burning {
            flush(&mut pen, current.take(), &mut out);
            continue;
        }
        moves += 1;
        let power = if o.gcode_max_s > 0.0 { s / o.gcode_max_s * 100.0 } else { 0.0 };
        if power > 100.0 {
            notes.add(format!("S{s} is above the maximum of {}; 100 % was used", o.gcode_max_s), line);
        }
        let key = ((power.min(100.0) * 1000.0).round() as u64, (feed * 1000.0).round() as u64);
        if current != Some(key) || pen.current() != Some(from) {
            flush(&mut pen, current.take(), &mut out);
            current = Some(key);
            pen.move_to(from);
        }
        if motion == 1 {
            if from != to {
                pen.line_to(to);
            }
            continue;
        }
        let ccw = motion == 3;
        let center = match r {
            Some(r) => {
                let d = to - from;
                let h2 = r * r - d.hypot2() / 4.0;
                if d.hypot() < 1e-9 || h2 < -1e-3 * r.abs().max(1.0) {
                    return Err(malformed("G-code", format!("line {line}: no arc with radius {} connects the points", r.abs())));
                }
                // A negative radius selects the longer arc.
                let side = if ccw == (r > 0.0) { 1.0 } else { -1.0 };
                from.midpoint(to) + Vec2::new(-d.y, d.x) / d.hypot() * h2.max(0.0).sqrt() * side
            }
            None if i.is_none() && j.is_none() => return Err(malformed("G-code", format!("line {line}: the arc has neither I/J nor R"))),
            None if centers_absolute => Point::new(i.unwrap_or(from.x), j.unwrap_or(from.y)),
            None => from + Vec2::new(i.unwrap_or(0.0), j.unwrap_or(0.0)),
        };
        let (r0, r1) = (from.distance(center), to.distance(center));
        if r0 < 1e-9 || (r0 - r1).abs() > 0.5_f64.min(0.05 * r0 + 0.02) {
            return Err(malformed("G-code", format!("line {line}: the arc end does not lie on its circle")));
        }
        let (a0, a1) = ((from - center).atan2(), (to - center).atan2());
        let tau = std::f64::consts::TAU;
        let mut sweep = if ccw { (a1 - a0).rem_euclid(tau) } else { -(a0 - a1).rem_euclid(tau) };
        if from.distance(to) < 1e-6 {
            sweep = if ccw { tau } else { -tau };
        }
        if sweep.abs() > std::f64::consts::PI {
            let half = sweep / 2.0;
            arc_by_center(&mut pen, center, half);
            pen.arc_to((half / 4.0).tan(), to);
        } else {
            // Ends exactly at the programmed point; the rounding of I and J goes into the bulge.
            pen.arc_to((sweep / 4.0).tan(), to);
        }
    }
    flush(&mut pen, current.take(), &mut out);
    if understood == 0 {
        return Err(malformed("G-code", "no line contains G-code"));
    }
    if moves > 0 && !ever_on {
        b.warn.add("the program never switches a laser on (M3 or M4); all G1, G2 and G3 moves were imported");
    }
    if dynamic {
        b.warn.add("dynamic power (M4) was read as constant power");
    }
    for (what, (count, lines)) in notes.0 {
        let list = lines.iter().map(ToString::to_string).collect::<Vec<_>>().join(", ");
        let more = if count > lines.len() { ", ..." } else { "" };
        b.warn.add(format!("{what} (line {list}{more})"));
    }
    for (n, ((power, feed), paths)) in out.into_iter().enumerate() {
        let (power, feed) = (power as f64 / 1000.0, feed as f64 / 1000.0);
        let op: OperationId = b.op(PALETTE[n % PALETTE.len()], OpKind::Line, &format!("{power:.1} % at {feed:.0} mm/min"));
        if let Ok(o) = b.project.operation_mut(op) {
            let l = &mut o.layers[0];
            debug_assert_eq!(l.mode, ProcessMode::Line);
            l.max_power = Percent(power);
            if feed > 0.0 {
                l.speed = MmPerSec(feed / 60.0);
            } else {
                b.warn.add("some moves have no feed rate; the default speed was used");
            }
        }
        for p in paths {
            let s = b.path(p, op, "");
            b.add(s);
        }
    }
    tick(progress, 0.95)?;
    Ok(b.finish("gcode"))
}
