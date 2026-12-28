//! HP-GL and the common parts of HP-GL/2. One plotter unit is 1/40 mm.
use crate::build::{Builder, OpKind, Rgb};
use crate::emit::{self, Node};
use crate::pen::{self, Pen, arc_by_center};
use crate::*;
use std::fmt::Write as _;
use taglio_document::{OperationId, PALETTE};
use taglio_geometry::{Affine, PathData, Point, Vec2};

const UNITS_PER_MM: f64 = 40.0;

pub struct Hpgl;
impl Translator for Hpgl {
    fn info(&self) -> FormatInfo {
        FormatInfo {
            id: "hpgl",
            name: "HPGL",
            extensions: &["plt", "hpgl", "hpg", "hgl"],
            read: Support::Partial("pen movements, arcs, rectangles, wedges, polygons and encoded polylines; labels are left out"),
            write: Support::Partial("pen movements only; images are left out"),
            geometry: "arcs are read exactly; everything is written as lines on a 0.025 mm grid",
            text: "written as paths; labels are not read",
            images: "none",
            colors: "one pen per operation; the colours themselves are not stored",
            units: "1/40 mm, or as scaled by IP and SC",
        }
    }
    fn detect(&self, b: &[u8]) -> Match {
        let head = String::from_utf8_lossy(&b[..b.len().min(1024)]);
        let head = head.trim_start_matches(|c: char| c.is_whitespace() || c == ';');
        let first = head.split([';', '\n']).next().unwrap_or("");
        let known = ["IN", "DF", "SP", "PU", "PA", "PD", "PR", "IP", "BP", "PG", "VS", "PS"];
        if head.starts_with("\x1b%")
            || head.starts_with("\x1b.")
            || (known.iter().any(|k| first.starts_with(k))
                && head.contains(';')
                && first[2..].bytes().all(|c| c.is_ascii_digit() || b" ,.-ABDEGINPRSUV".contains(&c)))
        {
            Match::Maybe
        } else {
            Match::No
        }
    }
    fn import(&self, bytes: &[u8], o: &ImportOptions, progress: &mut Progress<'_>) -> Result<Imported> {
        import(bytes, o, progress)
    }
    fn export(&self, p: &Project, r: &Resolver<'_>, o: &ExportOptions, progress: &mut Progress<'_>) -> Result<Exported> {
        export(p, r, o, progress)
    }
}

struct Plot {
    b: Builder,
    /// User units to millimetres.
    m: Affine,
    p1: Point,
    p2: Point,
    ip: bool,
    pos: Point,
    down: bool,
    relative: bool,
    pen_no: i64,
    colors: std::collections::HashMap<i64, Rgb>,
    ops: std::collections::HashMap<(i64, OpKind), OperationId>,
    pen: Pen,
    /// Polygon mode collects here instead of drawing.
    polygon: Option<Pen>,
    buffer: PathData,
    /// The next point starts a new part of the polygon, whatever the pen does.
    new_part: bool,
}
impl Plot {
    fn reset(&mut self) {
        self.flush();
        self.m = Affine::scale(1.0 / UNITS_PER_MM);
        (self.p1, self.p2, self.ip) = (Point::ZERO, Point::ZERO, false);
        (self.pos, self.down, self.relative, self.pen_no) = (Point::ZERO, false, false, 1);
    }
    fn op(&mut self, kind: OpKind) -> OperationId {
        let n = self.pen_no;
        if let Some(id) = self.ops.get(&(n, kind)) {
            return *id;
        }
        let standard = [[0, 0, 0], [255, 0, 0], [0, 255, 0], [255, 255, 0], [0, 0, 255], [255, 0, 255], [0, 255, 255]];
        let i = n.wrapping_sub(1).rem_euclid(PALETTE.len() as i64) as usize;
        let c = self.colors.get(&n).copied().unwrap_or_else(|| standard.get(i).copied().unwrap_or(PALETTE[i]));
        let id = self.b.op(c, kind, &format!("Pen {n}{}", if kind == OpKind::Fill { " (fill)" } else { "" }));
        self.ops.insert((n, kind), id);
        id
    }
    fn emit(&mut self, mut p: PathData, kind: OpKind) {
        for c in &mut p.contours {
            let n = c.nodes.len();
            if n > 2 && !c.closed && c.nodes[0].p.distance(c.nodes[n - 1].p) < 1e-6 {
                c.nodes.pop();
                c.closed = true;
            }
        }
        if p.is_empty() {
            return;
        }
        if self.pen_no == 0 {
            self.b.warn.add("something drawn without a pen (SP0) was left out");
            return;
        }
        let op = self.op(kind);
        let s = self.b.path(p, op, "");
        self.b.add(s);
    }
    fn flush(&mut self) {
        let p = std::mem::take(&mut self.pen).finish();
        self.emit(p, OpKind::Line);
        self.pen.move_to(self.pos);
    }
    fn go(&mut self, to: Point) {
        self.pos = to;
        let down = self.down && !std::mem::take(&mut self.new_part);
        match &mut self.polygon {
            Some(p) if down => p.line_to(to),
            Some(p) => p.move_to(to),
            None if down => self.pen.line_to(to),
            None => self.flush(),
        }
    }
    fn at(&self, x: f64, y: f64, relative: bool) -> Point {
        let c = self.m.as_coeffs();
        if relative { self.pos + Vec2::new(c[0] * x + c[2] * y, c[1] * x + c[3] * y) } else { self.m * Point::new(x, y) }
    }
    fn moves(&mut self, v: &[f64]) {
        for c in v.as_chunks::<2>().0 {
            let to = self.at(c[0], c[1], self.relative);
            self.go(to);
        }
    }
    /// Mirrored scaling turns the direction of arcs around.
    fn turn(&self) -> f64 {
        if self.m.determinant() < 0.0 { -1.0 } else { 1.0 }
    }
    fn arc(&mut self, center: Point, sweep: f64) {
        let sweep = sweep.clamp(-360.0, 360.0).to_radians() * self.turn();
        let end = center + (Affine::rotate(sweep) * (self.pos - center).to_point()).to_vec2();
        if self.down {
            let pen = self.polygon.as_mut().unwrap_or(&mut self.pen);
            arc_by_center(pen, center, sweep);
        } else {
            self.go(end);
        }
        self.pos = end;
    }
    fn rescale(&mut self, v: &[f64]) {
        self.flush();
        let plain = Affine::scale(1.0 / UNITS_PER_MM);
        if v.len() < 4 {
            self.m = plain;
            return;
        }
        let kind = v.get(4).copied().unwrap_or(0.0) as i64;
        if !self.ip && kind != 2 {
            self.b.warn.add("scaling (SC) without IP depends on the plotter; one user unit was read as one plotter unit");
            self.m = plain;
            return;
        }
        let d = self.p2 - self.p1;
        let (mut sx, mut sy) = if kind == 2 { (v[1], v[3]) } else { (d.x / (v[1] - v[0]), d.y / (v[3] - v[2])) };
        let mut o = self.p1;
        if kind == 1 {
            // Isotropic: the smaller scale for both, centred unless stated otherwise.
            let s = sx.abs().min(sy.abs());
            let share = |k: usize| v.get(k).map_or(0.5, |p| p.clamp(0.0, 100.0) / 100.0);
            o += Vec2::new((d.x - (v[1] - v[0]) * s * sx.signum()) * share(5), (d.y - (v[3] - v[2]) * s * sy.signum()) * share(6));
            (sx, sy) = (s * sx.signum(), s * sy.signum());
        }
        if !(sx.is_finite() && sy.is_finite() && sx != 0.0 && sy != 0.0) {
            self.b.warn.add("an invalid scaling (SC) was ignored");
            return;
        }
        self.m = plain * Affine::new([sx, 0.0, 0.0, sy, o.x - v[0] * sx, o.y - v[2] * sy]);
    }
    /// HP-GL/2 encoded polyline.
    fn encoded(&mut self, b: &[u8]) {
        let (mut shift, mut frac, mut up, mut absolute, mut pick) = (6u32, 0i32, false, false, false);
        let (mut value, mut bits) = (0u64, 0u32);
        let mut x: Option<f64> = None;
        self.down = true;
        for &c in b {
            if bits == 0 {
                match c {
                    b'7' => shift = 5,
                    b':' => pick = true,
                    b'<' => up = true,
                    b'=' => absolute = true,
                    b'>' => frac = i32::MAX,
                    _ => {}
                }
            }
            // The eighth bit is optional in 7-bit mode only.
            let c = if shift == 5 { c & 0x7F } else { c };
            let (digit, last) = match (shift, c) {
                (6, 63..=126) => (c - 63, false),
                (6, 191..=254) => (c - 191, true),
                (5, 63..=94) => (c - 63, false),
                (5, 95..=126) => (c - 95, true),
                _ => continue,
            };
            if bits < 60 {
                value |= (digit as u64) << bits;
            }
            bits += shift;
            if !last {
                continue;
            }
            let v = (value >> 1) as f64 * if value & 1 == 1 { -1.0 } else { 1.0 };
            (value, bits) = (0, 0);
            if frac == i32::MAX {
                frac = (v as i32).clamp(-30, 30);
            } else if pick {
                self.flush();
                self.pen_no = v as i64;
                pick = false;
            } else if let Some(px) = x.take() {
                let k = 0.5f64.powi(frac);
                let to = self.at(px * k, v * k, !absolute);
                self.down = !up;
                self.go(to);
                self.down = true;
                (up, absolute) = (false, false);
            } else {
                x = Some(v);
            }
        }
    }
    fn wedge(&self, v: &[f64]) -> Option<PathData> {
        let (r, start, sweep) = (*v.first()?, *v.get(1)?, *v.get(2)?);
        let c = self.pos;
        let mut p = Pen::default();
        let first = self.at(r * start.to_radians().cos(), r * start.to_radians().sin(), true);
        let full = sweep.abs() >= 360.0;
        p.move_to(if full { first } else { c });
        if !full {
            p.line_to(first);
        }
        arc_by_center(&mut p, c, sweep.clamp(-360.0, 360.0).to_radians() * self.turn());
        p.close();
        Some(p.finish())
    }
}
fn numbers(s: &[u8]) -> Vec<f64> {
    let s = String::from_utf8_lossy(s);
    // A sign also separates numbers, as in "10-5".
    let mut v = vec![];
    let mut cur = String::new();
    for c in s.chars().chain([',']) {
        let sep = !(c.is_ascii_digit() || c == '.' || c == '-' || c == '+');
        if (sep || c == '-' || c == '+') && !cur.is_empty() {
            v.extend(cur.parse::<f64>().ok().filter(|v| v.is_finite()));
            cur.clear();
        }
        if !sep {
            cur.push(c);
        }
    }
    v
}

fn import(bytes: &[u8], o: &ImportOptions, progress: &mut Progress<'_>) -> Result<Imported> {
    let _ = o;
    let mut p = Plot {
        b: Builder::new(),
        m: Affine::IDENTITY,
        p1: Point::ZERO,
        p2: Point::ZERO,
        ip: false,
        pos: Point::ZERO,
        down: false,
        relative: false,
        pen_no: 1,
        colors: Default::default(),
        ops: Default::default(),
        pen: Pen::default(),
        polygon: None,
        buffer: PathData::default(),
        new_part: false,
    };
    p.reset();
    let mut terminator = 3u8;
    let (mut i, mut n, mut known) = (0, 0usize, 0usize);
    while i < bytes.len() {
        n += 1;
        if n % 512 == 1 {
            tick(progress, 0.95 * i as f64 / bytes.len() as f64)?;
        }
        if bytes[i] == 0x1B {
            i += 1;
            if bytes.get(i) == Some(&b'.') {
                // Plotter control: a letter, then numbers up to a colon.
                i += 2;
                while bytes.get(i).is_some_and(|c| c.is_ascii_digit() || *c == b';') {
                    i += 1;
                }
                i += usize::from(bytes.get(i) == Some(&b':'));
            } else {
                // Printer language: ends with a capital letter or @.
                while bytes.get(i).is_some_and(|c| !(c.is_ascii_uppercase() || *c == b'@')) {
                    i += 1;
                }
                i += 1;
            }
            continue;
        }
        let (Some(a), Some(b)) = (bytes.get(i), bytes.get(i + 1)) else { break };
        if !(a.is_ascii_alphabetic() && b.is_ascii_alphabetic()) {
            i += 1;
            continue;
        }
        let cmd = [a.to_ascii_uppercase(), b.to_ascii_uppercase()];
        i += 2;
        let start = i;
        let find = |from: usize, f: &dyn Fn(u8) -> bool| bytes[from..].iter().position(|c| f(*c)).map_or(bytes.len(), |k| from + k);
        match &cmd {
            b"LB" => {
                i = (find(i, &|c| c == terminator) + 1).min(bytes.len());
                p.b.warn.add("a text label (LB) was left out; convert text to paths in the original application");
                continue;
            }
            b"DT" => {
                if let Some(c) = bytes.get(i).filter(|c| **c != b';') {
                    terminator = *c;
                    i += 1;
                }
                continue;
            }
            b"SM" => {
                i = find(i, &|c| c == b';');
                p.b.warn.add("symbol marks (SM) were left out");
                continue;
            }
            b"PE" => {
                i = find(i, &|c| c == b';');
                p.encoded(&bytes[start..i]);
                known += 1;
                continue;
            }
            _ => i = find(i, &|c| c == b';' || c == 0x1B || c.is_ascii_alphabetic()),
        }
        let v = numbers(&bytes[start..i]);
        known += 1;
        match &cmd {
            b"IN" | b"DF" => p.reset(),
            b"PU" => {
                p.down = false;
                if p.polygon.is_none() {
                    p.flush();
                }
                p.moves(&v);
            }
            b"PD" => {
                p.down = true;
                p.moves(&v);
            }
            b"PA" => {
                p.relative = false;
                p.moves(&v);
            }
            b"PR" => {
                p.relative = true;
                p.moves(&v);
            }
            b"SP" => {
                p.flush();
                p.pen_no = v.first().map_or(0, |v| *v as i64);
            }
            b"PC" if v.len() >= 4 => {
                p.colors.insert(v[0] as i64, [v[1], v[2], v[3]].map(|c| c.clamp(0.0, 255.0) as u8));
            }
            b"IP" => {
                if v.len() >= 4 {
                    (p.p1, p.p2, p.ip) = ((v[0], v[1]).into(), (v[2], v[3]).into(), true);
                }
            }
            b"SC" => p.rescale(&v),
            b"AA" | b"AR" if v.len() >= 3 => {
                let c = p.at(v[0], v[1], cmd[1] == b'R');
                p.arc(c, v[2]);
            }
            b"AT" | b"RT" if v.len() >= 4 => {
                let rel = &cmd == b"RT";
                let (a, m, e) = (p.pos, p.at(v[0], v[1], rel), p.at(v[2], v[3], rel));
                let (u, w) = (m - a, e - a);
                let k = 2.0 * u.cross(w);
                if k.abs() < 1e-9 {
                    p.go(e);
                } else {
                    let c = a + Vec2::new(w.y * u.hypot2() - u.y * w.hypot2(), u.x * w.hypot2() - w.x * u.hypot2()) / k;
                    let tau = std::f64::consts::TAU;
                    let d = ((e - c).atan2() - (a - c).atan2()).rem_euclid(tau);
                    let sweep = if k > 0.0 { d } else { d - tau };
                    let turn = p.turn();
                    p.arc(c, sweep.to_degrees() * turn);
                }
            }
            b"BZ" | b"BR" => {
                let rel = &cmd == b"BR";
                for q in v.as_chunks::<6>().0 {
                    let [a, b, c] = [0, 2, 4].map(|k| p.at(q[k], q[k + 1], rel));
                    if p.down {
                        p.polygon.as_mut().unwrap_or(&mut p.pen).cubic_to(a, b, c);
                        p.pos = c;
                    } else {
                        p.go(c);
                    }
                }
            }
            b"CI" if !v.is_empty() => {
                let c = pen::circle(Point::ZERO, 1.0);
                let k = p.m.as_coeffs();
                let c = c.transformed(
                    Affine::translate(p.pos.to_vec2()) * Affine::new([k[0], k[1], k[2], k[3], 0.0, 0.0]) * Affine::scale(v[0].abs()),
                );
                p.emit(c, OpKind::Line);
            }
            b"EA" | b"ER" | b"RA" | b"RR" if v.len() >= 2 => {
                let q = p.at(v[0], v[1], cmd[1] == b'R');
                let kind = if cmd[0] == b'R' { OpKind::Fill } else { OpKind::Line };
                p.emit(PathData::rect(taglio_geometry::Rect::from_points(p.pos, q), 0.0), kind);
            }
            b"EW" | b"WG" => {
                if let Some(w) = p.wedge(&v) {
                    p.emit(w, if cmd[0] == b'W' { OpKind::Fill } else { OpKind::Line });
                }
            }
            b"PM" => match v.first().map_or(0, |v| *v as i64) {
                0 => {
                    p.flush();
                    let mut q = Pen::default();
                    q.move_to(p.pos);
                    p.polygon = Some(q);
                }
                1 => {
                    if let Some(q) = &mut p.polygon {
                        q.close();
                        p.new_part = true;
                    }
                }
                _ => {
                    p.new_part = false;
                    if let Some(mut q) = p.polygon.take() {
                        q.close();
                        p.buffer = q.finish();
                        p.pen.move_to(p.pos);
                    }
                }
            },
            b"EP" => p.emit(p.buffer.clone(), OpKind::Line),
            b"FP" => p.emit(p.buffer.clone(), OpKind::Fill),
            b"LT" => {
                if !v.is_empty() && v[0] != 0.0 {
                    p.b.warn.add("a dashed line type (LT) was imported as a continuous line");
                }
            }
            b"RO" => {
                if v.first().is_some_and(|a| *a != 0.0) {
                    p.b.warn.add("rotation of the page (RO) was ignored");
                }
            }
            b"IW" => {
                if !v.is_empty() {
                    p.b.warn.add("a clipping window (IW) was ignored");
                }
            }
            // Settings without influence on the geometry.
            b"VS" | b"FS" | b"AS" | b"PW" | b"WU" | b"NP" | b"PC" | b"CR" | b"MC" | b"TR" | b"PS" | b"PG" | b"AF" | b"AH" | b"FR"
            | b"NR" | b"EC" | b"LA" | b"UL" | b"QL" | b"FT" | b"PT" | b"AC" | b"RF" | b"SV" | b"SI" | b"SR" | b"SL" | b"SS" | b"SA"
            | b"SD" | b"AD" | b"CS" | b"CA" | b"CP" | b"CF" | b"DI" | b"DR" | b"DV" | b"ES" | b"LO" | b"TD" | b"CT" | b"BP" | b"PB"
            | b"IM" | b"OI" | b"OS" | b"OE" | b"OH" | b"OP" | b"OA" | b"OC" | b"OF" | b"OO" | b"OW" | b"DP" | b"DC" | b"GM" | b"SB"
            | b"CO" => {}
            _ => {
                known -= 1;
                p.b.warn
                    .add(format!("the instruction {}{} is not supported or incomplete and was ignored", cmd[0] as char, cmd[1] as char));
            }
        }
    }
    p.flush();
    if known == 0 {
        return Err(malformed("HPGL", "it contains no plotter instructions"));
    }
    Ok(p.b.finish("hpgl"))
}

fn export(p: &Project, r: &Resolver<'_>, o: &ExportOptions, progress: &mut Progress<'_>) -> Result<Exported> {
    let mut d = emit::collect(p, r, o, false, progress)?;
    let mut pens: Vec<(Option<OperationId>, Vec<&PathData>)> = vec![];
    let leaves = d.leaves();
    let mut filled = false;
    for n in &leaves {
        let Node::Path(i) = n else { continue };
        filled |= i.fill;
        let id = i.op.map(|o| o.id);
        match pens.iter_mut().find(|p| p.0 == id) {
            Some(p) => p.1.push(&i.path),
            None => pens.push((id, vec![&i.path])),
        }
    }
    if pens.is_empty() {
        return Err(IoError::Invalid("there is nothing to export: HPGL can only hold paths, and the design has none".into()));
    }
    let mut s = String::from("IN;PA;\n");
    let (total, mut done) = (leaves.len(), 0usize);
    let unit = |v: f64| (v * UNITS_PER_MM).round() as i64;
    let mut negative = false;
    for (k, (_, paths)) in pens.iter().enumerate() {
        let _ = writeln!(s, "SP{};", k + 1);
        for path in paths {
            done += 1;
            if done % 64 == 1 {
                tick(progress, 0.6 + 0.35 * done as f64 / total as f64)?;
            }
            for l in path.flatten(o.tolerance) {
                let mut v: Vec<(i64, i64)> = l.pts.iter().map(|q| (unit(q.x), unit(q.y))).collect();
                if l.closed {
                    v.push(v[0]);
                }
                v.dedup();
                negative |= v.iter().any(|q| q.0 < 0 || q.1 < 0);
                let _ = write!(s, "PU{},{};", v[0].0, v[0].1);
                // Older plotters have small input buffers.
                for c in v[1..].chunks(40) {
                    let list: Vec<String> = c.iter().map(|q| format!("{},{}", q.0, q.1)).collect();
                    let _ = write!(s, "PD{};", list.join(","));
                }
                s.push('\n');
            }
        }
    }
    s.push_str("PU;SP0;\n");
    let used = pens.len();
    d.warn.add("curves were written as short lines on the 0.025 mm grid of HPGL");
    if used > 8 {
        d.warn.add(format!("{} pens are used; many plotters have only 8", used));
    }
    if filled {
        d.warn.add("filled shapes were written as outlines");
    }
    if negative {
        d.warn.add("some coordinates are negative; plotters may clip them");
    }
    Ok(Exported { bytes: s.into_bytes(), report: d.report("hpgl") })
}
