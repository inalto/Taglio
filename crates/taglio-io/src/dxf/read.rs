use super::tags::{self, Record};
use super::{aci, text};
use crate::build::{Builder, OpKind, Rgb, finite};
use crate::nurbs::{self, Spline};
use crate::pen::{self, Pen};
use crate::*;
use std::collections::HashMap;
use std::f64::consts::TAU;
use taglio_document::{HAlign, OperationId, PALETTE, Shape, ShapeKind, TextShape, VAlign};
use taglio_geometry::{Affine, Contour, Node, NodeId, PathData, Point, Segment, Vec2};

/// Blocks inside blocks.
const MAX_DEPTH: u32 = 32;
/// Entities after expanding all block references.
const MAX_ENTITIES: usize = 2_000_000;
const MAX_VERTICES: usize = 20_000_000;

struct Layer {
    color: Rgb,
    skip: Option<&'static str>,
    dashed: bool,
}
struct Block<'a> {
    base: Point,
    entities: &'a [Record],
}
/// Inherited while expanding blocks.
#[derive(Clone, Copy)]
struct Ctx<'a> {
    m: Affine,
    layer: &'a str,
    color: Rgb,
    depth: u32,
    top: bool,
}
struct Reader<'a, 'o, 'p> {
    b: Builder,
    o: &'o ImportOptions,
    layers: HashMap<String, Layer>,
    styles: HashMap<String, String>,
    blocks: HashMap<String, Block<'a>>,
    ops: HashMap<(String, Rgb, OpKind), OperationId>,
    /// Colour given to each layer's operations, unique per layer and source colour.
    taken: HashMap<Rgb, (String, Rgb)>,
    seen: usize,
    vertices: usize,
    top: usize,
    total: usize,
    progress: &'o mut Progress<'p>,
}

pub(super) fn import(bytes: &[u8], o: &ImportOptions, progress: &mut Progress<'_>) -> Result<Imported> {
    tick(progress, 0.0)?;
    let recs = tags::parse(bytes)?;
    tick(progress, 0.3)?;
    let mut r = Reader {
        b: Builder::new(),
        o,
        layers: HashMap::new(),
        styles: HashMap::new(),
        blocks: HashMap::new(),
        ops: HashMap::new(),
        taken: HashMap::new(),
        seen: 0,
        vertices: 0,
        top: 0,
        total: 1,
        progress,
    };
    if let Some(d) = &recs.damage {
        r.b.warn.add(format!("the DXF file is damaged or incomplete ({d}); everything before that point was imported"));
    }
    let (mut unit, mut entities): (Option<i64>, &[Record]) = (None, &[]);
    let list = &recs.list;
    let mut i = 0;
    while i < list.len() {
        if list[i].kind != "SECTION" {
            i += 1;
            continue;
        }
        let end = list[i + 1..].iter().position(|r| r.kind == "ENDSEC" || r.kind == "SECTION").map_or(list.len(), |k| i + 1 + k);
        let body = &list[i + 1..end];
        match list[i].str(2).unwrap_or("").trim() {
            "HEADER" => {
                let at = list[i].tags.iter().position(|t| t.code == 9 && t.value.trim() == "$INSUNITS");
                unit = at.and_then(|k| list[i].tags.get(k + 1)).and_then(|t| tags::number(&t.value)).map(|v| v as i64);
            }
            "TABLES" => r.tables(body),
            "BLOCKS" => r.read_blocks(body),
            "ENTITIES" => entities = body,
            _ => {}
        }
        i = end;
    }
    let mm = match unit.unwrap_or(0) {
        1 => 25.4,
        2 => 304.8,
        3 => 1_609_344.0,
        4 => 1.0,
        5 => 10.0,
        6 => 1000.0,
        7 => 1e6,
        8 => 25.4e-6,
        9 => 0.0254,
        10 => 914.4,
        13 => 1e-3,
        14 => 100.0,
        15 => 1e4,
        16 => 1e5,
        n => {
            r.b.warn.add(if n == 0 {
                format!("the drawing states no unit; one unit was read as {} mm", o.unit_mm)
            } else {
                format!("the drawing unit {n} is not usable; one unit was read as {} mm", o.unit_mm)
            });
            o.unit_mm
        }
    };
    r.total = entities.len().max(1);
    let ctx = Ctx { m: Affine::scale(mm), layer: "0", color: [0; 3], depth: 0, top: true };
    for s in r.entities(entities, ctx)? {
        r.b.add(Some(s));
    }
    Ok(r.b.finish("dxf"))
}

fn key(s: &str) -> String {
    s.trim().to_lowercase()
}
/// Map from the entity's own plane to the drawing (the "arbitrary axis algorithm"), projected
/// onto XY. The second result is false when the plane is tilted.
fn plane(r: &Record) -> (Affine, bool) {
    let n = [r.num(210).unwrap_or(0.0), r.num(220).unwrap_or(0.0), r.num(230).unwrap_or(1.0)];
    let len = n.iter().map(|v| v * v).sum::<f64>().sqrt();
    if len < 1e-12 || (n[0] == 0.0 && n[1] == 0.0 && n[2] > 0.0) {
        return (Affine::IDENTITY, true);
    }
    let n = n.map(|v| v / len);
    let cross = |a: [f64; 3], b: [f64; 3]| [a[1] * b[2] - a[2] * b[1], a[2] * b[0] - a[0] * b[2], a[0] * b[1] - a[1] * b[0]];
    let x = cross(if n[0].abs() < 1.0 / 64.0 && n[1].abs() < 1.0 / 64.0 { [0.0, 1.0, 0.0] } else { [0.0, 0.0, 1.0] }, n);
    let l = x.iter().map(|v| v * v).sum::<f64>().sqrt();
    let x = x.map(|v| v / l);
    let y = cross(n, x);
    let z = r.num(38).or(r.num(30)).unwrap_or(0.0);
    (Affine::new([x[0], x[1], y[0], y[1], n[0] * z, n[1] * z]), n[2].abs() > 0.999_999)
}

impl<'a> Reader<'a, '_, '_> {
    fn tables(&mut self, body: &[Record]) {
        for r in body {
            let Some(name) = r.str(2) else { continue };
            match r.kind.as_str() {
                "LAYER" => {
                    let index = r.int(62).unwrap_or(7);
                    let color = r.int(420).map(true_color).unwrap_or_else(|| aci(index.unsigned_abs().min(255) as u8));
                    let skip = if r.int(70).unwrap_or(0) & 1 != 0 {
                        Some("frozen")
                    } else if index < 0 {
                        Some("switched off")
                    } else if name.trim().eq_ignore_ascii_case("defpoints") {
                        Some("not plotted")
                    } else {
                        None
                    };
                    self.layers.insert(key(name), Layer { color, skip, dashed: r.str(6).is_some_and(dashed) });
                }
                "STYLE" => {
                    let family = r.str(1000).filter(|s| !s.trim().is_empty() && !s.contains('|')).map(|s| s.trim().to_owned());
                    let file = r.str(3).unwrap_or("").trim();
                    let file = file.rsplit(['/', '\\']).next().unwrap_or(file);
                    let font = family.unwrap_or_else(|| match file.rsplit_once('.') {
                        Some((s, e)) if !e.eq_ignore_ascii_case("shx") => s.into(),
                        Some(_) => file.into(),
                        None if file.is_empty() => String::new(),
                        None => format!("{file}.shx"),
                    });
                    self.styles.insert(key(name), font);
                }
                _ => {}
            }
        }
    }
    fn read_blocks(&mut self, body: &'a [Record]) {
        let mut i = 0;
        while i < body.len() {
            if body[i].kind != "BLOCK" {
                i += 1;
                continue;
            }
            let end = body[i + 1..].iter().position(|r| r.kind == "ENDBLK" || r.kind == "BLOCK").map_or(body.len(), |k| i + 1 + k);
            if let Some(name) = body[i].str(2) {
                self.blocks.insert(key(name), Block { base: body[i].point(10).unwrap_or_default(), entities: &body[i + 1..end] });
            }
            i = end;
        }
    }
    fn color_of(&self, r: &Record, layer: &str, ctx: Ctx<'_>) -> Rgb {
        if let Some(c) = r.int(420) {
            return true_color(c);
        }
        match r.int(62) {
            Some(0) => ctx.color,
            Some(i @ 1..=255) => aci(i as u8),
            _ => self.layers.get(&key(layer)).map_or([0; 3], |l| l.color),
        }
    }
    /// Operation for a layer and colour. Layers never share an operation, nor its colour.
    fn op(&mut self, layer: &str, color: Rgb, kind: OpKind) -> OperationId {
        let k = (key(layer), color, kind);
        if let Some(id) = self.ops.get(&k) {
            return *id;
        }
        let own = (k.0.clone(), color);
        let mut shown = color;
        if self.taken.get(&color).is_some_and(|t| *t != own) {
            let known = self.taken.iter().filter(|(_, t)| **t == own).map(|(c, _)| *c).min();
            if let Some(c) = known.or_else(|| PALETTE.iter().copied().find(|c| !self.taken.contains_key(c))) {
                self.b.warn.add("several layers use the same colour; they were given different colours to keep their operations apart");
                shown = c;
            }
        }
        self.taken.entry(shown).or_insert(own);
        let base = self.layers.get(&k.0).map_or([0; 3], |l| l.color);
        let mut name = layer.trim().to_owned();
        if color != base {
            name += &format!(" #{:02x}{:02x}{:02x}", color[0], color[1], color[2]);
        }
        if kind == OpKind::Fill {
            name += " (fill)";
        }
        let id = self.b.op(shown, kind, &name);
        self.ops.insert(k, id);
        id
    }

    fn entities(&mut self, list: &'a [Record], ctx: Ctx<'a>) -> Result<Vec<Shape>> {
        let mut out = vec![];
        let mut loose: Vec<(OperationId, Vec<Contour>)> = vec![];
        let mut i = 0;
        while i < list.len() {
            let r = &list[i];
            i += 1;
            self.seen += 1;
            if self.seen > MAX_ENTITIES {
                return Err(IoError::TooLarge(format!("the drawing expands to more than {MAX_ENTITIES} entities")));
            }
            if ctx.top {
                self.top = i;
            }
            if self.seen % 64 == 1 {
                tick(self.progress, 0.3 + 0.7 * self.top as f64 / self.total as f64)?;
            }
            // Entities followed by their own list: polyline vertices and block attributes.
            let mut tail: &[Record] = &[];
            let owns = matches!(r.kind.as_str(), "POLYLINE" | "INSERT");
            if owns {
                let part = if r.kind == "POLYLINE" { "VERTEX" } else { "ATTRIB" };
                let n = list[i..].iter().take_while(|r| r.kind == part).count();
                tail = &list[i..i + n];
                i += n;
            }
            if matches!(r.kind.as_str(), "SEQEND" | "ENDBLK" | "VIEWPORT" | "ATTDEF" | "VERTEX" | "ACAD_PROXY_ENTITY") {
                if r.kind == "ACAD_PROXY_ENTITY" {
                    self.b.warn.add("an object of a third-party application was left out");
                }
                continue;
            }
            if r.int(67) == Some(1) {
                self.b.warn.add("an entity on a paper layout was left out; only the model is imported");
                continue;
            }
            if r.int(60) == Some(1) {
                self.b.warn.add("an invisible entity was left out");
                continue;
            }
            // Layer 0 inside a block means the layer of the block reference.
            let own = r.str(8).unwrap_or("0");
            let layer = if own.trim() == "0" { ctx.layer } else { own };
            let info = self.layers.get(&key(layer));
            if let Some(why) = info.and_then(|l| l.skip) {
                self.b.warn.add(format!("layer '{}' is {why}; its content was left out", layer.trim()));
                continue;
            }
            if r.str(6).map_or(info.is_some_and(|l| l.dashed), dashed) {
                self.b.warn.add("a dashed line type was imported as a continuous line");
            }
            let color = self.color_of(r, layer, ctx);
            let here = Ctx { layer, color, top: false, depth: ctx.depth + 1, ..ctx };
            match r.kind.as_str() {
                "INSERT" => {
                    let s = self.insert(r, here)?;
                    out.extend(s);
                    for a in tail.iter().filter(|a| a.int(70).unwrap_or(0) & 1 == 0) {
                        let layer = a.str(8).map_or(layer, |l| if l.trim() == "0" { layer } else { l });
                        let color = self.color_of(a, layer, here);
                        out.extend(self.text(a, layer, color, ctx.m));
                    }
                }
                "DIMENSION" => match r.str(2).map(key).filter(|b| self.blocks.contains_key(b)) {
                    Some(b) => {
                        let v = self.block(&b, here)?;
                        self.b.warn.add("a dimension was imported as its lines and text");
                        out.extend(self.b.group("Dimension", v));
                    }
                    None => self.b.warn.add("a dimension without a drawn block was left out"),
                },
                "TEXT" | "MTEXT" => out.extend(self.text(r, layer, color, ctx.m)),
                _ => {
                    let Some((path, fill)) = self.geometry(r, tail, ctx.m)? else { continue };
                    let path = path.transformed(ctx.m);
                    let op = self.op(layer, color, if fill { OpKind::Fill } else { OpKind::Line });
                    let open = path.contours.iter().all(|c| !c.closed);
                    if self.o.join && open && finite(&path) {
                        match loose.iter_mut().find(|l| l.0 == op) {
                            Some(l) => l.1.extend(path.contours),
                            None => loose.push((op, path.contours)),
                        }
                    } else {
                        out.extend(self.b.path(path, op, ""));
                    }
                }
            }
        }
        for (op, v) in loose {
            for c in join(v, 0.01) {
                let s = self.b.path(PathData { contours: vec![c] }, op, "");
                out.extend(s);
            }
        }
        Ok(out)
    }
    fn block(&mut self, name: &str, ctx: Ctx<'a>) -> Result<Vec<Shape>> {
        if ctx.depth > MAX_DEPTH {
            self.b.warn.add(format!("block '{name}' contains itself or is nested more than {MAX_DEPTH} levels deep and was cut off"));
            return Ok(vec![]);
        }
        match self.blocks.get(name).map(|b| (b.base, b.entities)) {
            Some((base, e)) => self.entities(e, Ctx { m: ctx.m * Affine::translate(-base.to_vec2()), ..ctx }),
            None => Ok(vec![]),
        }
    }
    fn insert(&mut self, r: &'a Record, ctx: Ctx<'a>) -> Result<Option<Shape>> {
        let name = r.str(2).unwrap_or("").trim();
        let k = key(name);
        if !self.blocks.contains_key(&k) {
            self.b.warn.add(format!("block '{name}' is not defined in the file; its reference was left out"));
            return Ok(None);
        }
        let ocs = self.plane(r);
        let at = r.point(10).unwrap_or_default();
        let scale = |c: i32| r.num(c).filter(|v| *v != 0.0).unwrap_or(1.0);
        let (cols, rows) = (r.int(70).unwrap_or(1).max(1), r.int(71).unwrap_or(1).max(1));
        if cols.saturating_mul(rows) > MAX_ENTITIES as i64 {
            return Err(IoError::TooLarge(format!("block '{name}' is repeated {cols} x {rows} times")));
        }
        let (dx, dy) = (r.num(44).unwrap_or(0.0), r.num(45).unwrap_or(0.0));
        let place = ctx.m * ocs * Affine::translate(at.to_vec2()) * Affine::rotate(r.num(50).unwrap_or(0.0).to_radians());
        let mut v = vec![];
        for row in 0..rows {
            for col in 0..cols {
                let m = place * Affine::translate((col as f64 * dx, row as f64 * dy)) * Affine::scale_non_uniform(scale(41), scale(42));
                let one = self.block(&k, Ctx { m, ..ctx })?;
                if cols * rows == 1 {
                    v = one;
                } else {
                    v.extend(self.b.group(name, one));
                }
            }
        }
        Ok(self.b.group(name, v))
    }
    fn plane(&mut self, r: &Record) -> Affine {
        let (m, flat) = plane(r);
        if !flat {
            self.b.warn.add("an entity outside the drawing plane was projected onto it");
        }
        m
    }
    /// Geometry of an entity in drawing units, and whether it is a filled area.
    fn geometry(&mut self, r: &Record, tail: &[Record], m: Affine) -> Result<Option<(PathData, bool)>> {
        let bad = |s: &mut Self, why: &str| {
            s.b.warn.add(format!("a {} was left out: {why}", r.kind));
            Ok(None)
        };
        let mut pen = Pen::default();
        let mut path = match r.kind.as_str() {
            "LINE" => {
                let (Some(a), Some(b)) = (r.point(10), r.point(11)) else { return bad(self, "it has no end points") };
                if (r.num(30).unwrap_or(0.0) - r.num(31).unwrap_or(0.0)).abs() > 1e-9 {
                    self.b.warn.add("an entity outside the drawing plane was projected onto it");
                }
                if a == b {
                    return bad(self, "it has no length");
                }
                pen.move_to(a);
                pen.line_to(b);
                pen.finish()
            }
            "CIRCLE" | "ARC" => {
                let (Some(c), Some(rad)) = (r.point(10), r.num(40).filter(|v| *v > 0.0)) else {
                    return bad(self, "it has no valid radius");
                };
                let sweep = (r.num(51).unwrap_or(360.0) - r.num(50).unwrap_or(0.0)).rem_euclid(360.0);
                let p = if r.kind == "CIRCLE" || !(1e-9..360.0 - 1e-9).contains(&sweep) {
                    pen::circle(c, rad)
                } else {
                    pen.move_to(c + Vec2::from_angle(r.num(50).unwrap_or(0.0).to_radians()) * rad);
                    pen::arc_by_center(&mut pen, c, sweep.to_radians());
                    pen.finish()
                };
                p.transformed(self.plane(r))
            }
            "ELLIPSE" => {
                let (Some(c), Some(a), Some(ratio)) = (r.point(10), r.point(11).map(Point::to_vec2), r.num(40).filter(|v| *v > 0.0)) else {
                    return bad(self, "it has no valid axes");
                };
                if a.hypot() < 1e-12 {
                    return bad(self, "it has no valid axes");
                }
                let (_, flat) = plane(r);
                if !flat {
                    self.b.warn.add("an entity outside the drawing plane was projected onto it");
                }
                let side = if r.num(230).unwrap_or(1.0) < 0.0 { -1.0 } else { 1.0 };
                let b = Vec2::new(-a.y, a.x) * ratio * side;
                let (t0, t1) = (r.num(41).unwrap_or(0.0), r.num(42).unwrap_or(TAU));
                let mut sweep = (t1 - t0).rem_euclid(TAU);
                let full = !(1e-9..TAU - 1e-9).contains(&sweep);
                if full {
                    sweep = TAU;
                }
                pen.move_to(c + a * t0.cos() + b * t0.sin());
                if (ratio - 1.0).abs() < 1e-9 {
                    pen::arc_by_center(&mut pen, c, sweep * side);
                } else {
                    pen::ellipse_arc(&mut pen, c, a, b, t0, sweep);
                }
                if full {
                    pen.close();
                }
                pen.finish()
            }
            "LWPOLYLINE" => {
                let mut v: Vec<(Point, f64)> = vec![];
                let mut x = None;
                for t in &r.tags {
                    let n = || tags::number(&t.value);
                    match t.code {
                        10 => x = n(),
                        20 => v.extend(x.take().zip(n()).map(|p| (p.into(), 0.0))),
                        42 => {
                            if let (Some(l), Some(b)) = (v.last_mut(), n()) {
                                l.1 = b;
                            }
                        }
                        _ => {}
                    }
                }
                self.count(v.len())?;
                bulged(&v, r.int(70).unwrap_or(0) & 1 != 0).transformed(self.plane(r))
            }
            "POLYLINE" => {
                let flags = r.int(70).unwrap_or(0);
                if flags & (16 | 64) != 0 {
                    return bad(self, "it is a 3D mesh");
                }
                self.count(tail.len())?;
                let mut z = tail.iter().filter_map(|v| v.num(30));
                let three = flags & 8 != 0;
                if three && z.next().is_some_and(|a| z.any(|b| (a - b).abs() > 1e-9)) {
                    self.b.warn.add("an entity outside the drawing plane was projected onto it");
                }
                // Flag 16 marks control points of a fitted curve, which are not on it.
                let v: Vec<_> = tail
                    .iter()
                    .filter(|v| v.int(70).unwrap_or(0) & 16 == 0)
                    .filter_map(|v| Some((v.point(10)?, v.num(42).unwrap_or(0.0))))
                    .collect();
                let p = bulged(&v, flags & 1 != 0);
                if three { p } else { p.transformed(self.plane(r)) }
            }
            "SPLINE" => {
                let points = r.points(10);
                self.count(points.len())?;
                let closed = r.int(70).unwrap_or(0) & 1 != 0;
                let mut p = if points.is_empty() {
                    self.b.warn.add("a spline given only by fit points was interpolated and may differ slightly");
                    nurbs::through_points(&r.points(11), closed)
                } else {
                    let tol = self.o.tolerance / m.determinant().abs().sqrt().max(1e-12);
                    let s = Spline {
                        degree: r.int(71).unwrap_or(3).clamp(0, 99) as usize,
                        knots: r.all(40).collect(),
                        points,
                        weights: r.all(41).collect(),
                    };
                    match s.to_path(tol) {
                        Ok(p) => p,
                        Err(e) => return bad(self, e),
                    }
                };
                for c in &mut p.contours {
                    let n = c.nodes.len();
                    if !c.closed && n > 2 && c.nodes[0].p.distance(c.nodes[n - 1].p) < 1e-7 * (1.0 + c.nodes[0].p.to_vec2().hypot()) {
                        c.nodes.pop();
                        c.closed = true;
                    }
                }
                straighten(&mut p);
                crate::arcs::recover(&p)
            }
            "SOLID" | "TRACE" => {
                let v: Vec<Point> = [10, 11, 13, 12].iter().filter_map(|c| r.point(*c)).collect();
                if v.len() < 3 {
                    return bad(self, "it has too few corners");
                }
                let mut c = Contour::from_points(v, true);
                c.nodes.dedup_by(|a, b| a.p == b.p);
                return Ok(Some((PathData { contours: vec![c] }.transformed(self.plane(r)), true)));
            }
            "POINT" => {
                self.b.warn.add("a point has no length and was left out");
                return Ok(None);
            }
            "HATCH" => {
                self.b.warn.add("a hatch was left out; assign a fill operation to its outline instead");
                return Ok(None);
            }
            "3DFACE" | "3DSOLID" | "MESH" | "BODY" | "REGION" | "SURFACE" => {
                self.b.warn.add("a 3D object was left out; only 2D drawings are imported");
                return Ok(None);
            }
            k => {
                self.b.warn.add(format!("{} entities are not supported and were left out", k.chars().take(40).collect::<String>()));
                return Ok(None);
            }
        };
        path.contours.retain(|c| c.nodes.len() > 1);
        if path.is_empty() {
            return bad(self, "it has no length");
        }
        Ok(Some((path, false)))
    }
    fn count(&mut self, n: usize) -> Result<()> {
        self.vertices += n;
        if self.vertices > MAX_VERTICES {
            return Err(IoError::TooLarge(format!("the drawing expands to more than {MAX_VERTICES} vertices")));
        }
        Ok(())
    }
    fn text(&mut self, r: &Record, layer: &str, color: Rgb, m: Affine) -> Option<Shape> {
        let multi = r.kind == "MTEXT";
        let raw: String =
            if multi { r.tags.iter().filter(|t| t.code == 3 || t.code == 1).map(|t| t.value.as_str()).collect() } else { r.str(1)?.into() };
        let (text, lost) = if multi { text::multi_line(&raw) } else { text::single_line(&raw) };
        if lost {
            self.b.warn.add("inline text formatting (fonts, colours, underlines, stacking) was removed");
        }
        if text.trim().is_empty() {
            return None;
        }
        // Braces start a variable field in Taglio; doubled they stand for themselves.
        let text = text.replace('{', "{{").replace('}', "}}");
        let height = r.num(40).filter(|h| *h > 0.0)?;
        // Uniform part of the scale goes into the text height, the rest stays in the transform.
        let k = m.determinant().abs().sqrt();
        if !(k > 1e-12 && k.is_finite()) {
            return None;
        }
        let mut t = TextShape {
            text,
            height: height * k,
            font: self.styles.get(&key(r.str(7).unwrap_or("standard"))).cloned().unwrap_or_default(),
            ..Default::default()
        };
        let base = r.point(10)?;
        let (mut at, mut angle) = (base, r.num(50).unwrap_or(0.0).to_radians());
        let mut local = Affine::IDENTITY;
        let mut ocs = Affine::IDENTITY;
        if multi {
            if let Some(d) = r.point(11).filter(|d| d.to_vec2().hypot() > 1e-12) {
                angle = d.to_vec2().atan2();
            }
            let a = r.int(71).unwrap_or(1).clamp(1, 9) - 1;
            t.h_align = [HAlign::Left, HAlign::Center, HAlign::Right][a as usize % 3];
            t.v_align = [VAlign::Top, VAlign::Middle, VAlign::Bottom][a as usize / 3];
            let longest = t.text.lines().map(|l| l.chars().count()).max().unwrap_or(0) as f64;
            if r.num(41).is_some_and(|w| w > 0.0 && longest * height * 0.8 > w) {
                self.b.warn.add("automatic line breaks of a paragraph text were not applied; check its width");
            }
        } else {
            ocs = self.plane(r);
            let (h, v) = (r.int(72).unwrap_or(0), r.int(73).or(r.int(74)).unwrap_or(0));
            let second = r.point(11);
            match (h, second) {
                (3 | 5, Some(e)) if e.distance(base) > 1e-9 => {
                    t.fit_width = Some(e.distance(base) * k);
                    angle = (e - base).atan2();
                }
                _ => {
                    if (h, v) != (0, 0) {
                        at = second.unwrap_or(base);
                    }
                    t.h_align = match h {
                        1 | 4 => HAlign::Center,
                        2 => HAlign::Right,
                        _ => HAlign::Left,
                    };
                    t.v_align = match v {
                        _ if h == 4 => VAlign::Middle,
                        1 => VAlign::Bottom,
                        2 => VAlign::Middle,
                        3 => VAlign::Top,
                        _ => VAlign::Baseline,
                    };
                }
            }
            let mirror = r.int(71).unwrap_or(0);
            let wide = if t.fit_width.is_some() { 1.0 } else { r.num(41).filter(|w| *w > 0.0).unwrap_or(1.0) };
            let slant = r.num(51).unwrap_or(0.0).to_radians().tan();
            let slant = if slant.abs() < 10.0 { slant } else { 0.0 };
            local =
                Affine::new([if mirror & 2 != 0 { -wide } else { wide }, 0.0, slant, if mirror & 4 != 0 { -1.0 } else { 1.0 }, 0.0, 0.0]);
        }
        let op = self.op(layer, color, OpKind::Fill);
        let mut s = Shape::new(ShapeKind::Text(t), Some(op));
        s.transform = m * ocs * Affine::translate(at.to_vec2()) * Affine::rotate(angle) * local * Affine::scale(1.0 / k);
        if s.transform.as_coeffs().iter().any(|v| !v.is_finite()) {
            self.b.warn.add("a text with an invalid position was left out");
            return None;
        }
        self.b.count("texts");
        Some(s)
    }
}
fn true_color(v: i64) -> Rgb {
    [(v >> 16) as u8, (v >> 8) as u8, v as u8]
}
fn dashed(name: &str) -> bool {
    !matches!(name.trim().to_ascii_uppercase().as_str(), "" | "CONTINUOUS" | "BYLAYER" | "BYBLOCK")
}
fn bulged(v: &[(Point, f64)], closed: bool) -> PathData {
    let mut pen = Pen::default();
    let Some(first) = v.first() else { return pen.finish() };
    pen.move_to(first.0);
    for w in v.windows(2) {
        // Repeated vertices are common and carry no geometry.
        if w[0].0.distance(w[1].0) > 1e-12 {
            pen.arc_to(w[0].1, w[1].0);
        }
    }
    let last = v[v.len() - 1];
    if closed {
        if last.0.distance(first.0) > 1e-9 {
            pen.arc_to(last.1, first.0);
        }
        pen.close();
    }
    pen.finish()
}
/// Cubics that are evenly divided straight lines become lines again.
fn straighten(p: &mut PathData) {
    for c in &mut p.contours {
        for i in 0..c.segment_count() {
            let (a, s, b) = c.segment(i);
            if let Segment::Cubic { c1, c2 } = s {
                let e = 1e-7 * (1.0 + a.to_vec2().hypot().max(b.to_vec2().hypot()));
                if c1.distance(a.lerp(b, 1.0 / 3.0)) < e && c2.distance(a.lerp(b, 2.0 / 3.0)) < e {
                    c.nodes[i].seg = Segment::Line;
                }
            }
        }
    }
}
/// Join open contours whose ends touch. Uses a grid so that drawings with many thousands of
/// separate lines stay fast.
fn join(v: Vec<Contour>, tol: f64) -> Vec<Contour> {
    let cell = |p: Point| ((p.x / tol / 2.0).floor() as i64, (p.y / tol / 2.0).floor() as i64);
    let mut grid: HashMap<(i64, i64), Vec<(usize, bool)>> = HashMap::new();
    for (i, c) in v.iter().enumerate() {
        for (p, end) in [(c.nodes[0].p, false), (c.nodes[c.nodes.len() - 1].p, true)] {
            grid.entry(cell(p)).or_default().push((i, end));
        }
    }
    let mut left: Vec<Option<Contour>> = v.into_iter().map(Some).collect();
    // Nearest unused end around `p`, removed from the pool; oriented to start at `p`.
    let mut take = |left: &mut Vec<Option<Contour>>, p: Point| -> Option<Contour> {
        let (cx, cy) = cell(p);
        let mut best: Option<(f64, usize, bool)> = None;
        for (dx, dy) in (-1..=1).flat_map(|x| (-1..=1).map(move |y| (x, y))) {
            let Some(list) = grid.get_mut(&(cx + dx, cy + dy)) else { continue };
            list.retain(|(i, _)| left[*i].is_some());
            for &(i, end) in list.iter() {
                let Some(c) = &left[i] else { continue };
                let q = if end { c.nodes[c.nodes.len() - 1].p } else { c.nodes[0].p };
                let k = (p.distance(q), i, end);
                if k.0 <= tol && best.is_none_or(|b| k.0 < b.0 || (k.0 == b.0 && (k.1, k.2) < (b.1, b.2))) {
                    best = Some(k);
                }
            }
        }
        let (_, i, end) = best?;
        let mut c = left[i].take()?;
        if end {
            c.reverse();
        }
        Some(c)
    };
    let mut out = vec![];
    for i in 0..left.len() {
        let Some(mut c) = left[i].take() else { continue };
        for _ in 0..2 {
            while let Some(n) = {
                let (s, e) = (c.nodes[0].p, c.nodes[c.nodes.len() - 1].p);
                let closed = c.nodes.len() > 2 && s.distance(e) <= tol;
                if closed { None } else { take(&mut left, e) }
            } {
                if let Some(l) = c.nodes.last_mut() {
                    l.seg = n.nodes[0].seg;
                }
                c.nodes.extend(n.nodes[1..].iter().copied());
            }
            // Extend the other end too, then restore the direction.
            c.reverse();
        }
        let n = c.nodes.len();
        if n > 2 && c.nodes[0].p.distance(c.nodes[n - 1].p) <= tol {
            c.nodes.pop();
            c.closed = true;
        }
        for (k, n) in c.nodes.iter_mut().enumerate() {
            *n = Node { id: NodeId(k as u32), ..*n };
        }
        out.push(c);
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn joining_keeps_arcs_and_direction() {
        let line = |a: (f64, f64), b: (f64, f64)| Contour::from_points([a, b].map(Point::from), false);
        let mut arc = line((10., 10.), (10., 0.));
        arc.nodes[0].seg = Segment::Arc { bulge: 0.5 };
        let v = join(vec![line((0., 0.), (10., 0.)), arc.clone(), line((0., 10.), (10., 10.)), line((50., 0.), (60., 0.))], 0.01);
        assert_eq!(v.len(), 2);
        assert_eq!((v[0].nodes.len(), v[0].closed, v[1].nodes.len()), (4, false, 2));
        let len: f64 = v[0].length();
        assert!((len - 20. - arc.length()).abs() < 1e-9, "{len}");
        assert_eq!(v[0].start(), Some(Point::ZERO));
        let v = join(vec![line((0., 0.), (10., 0.)), line((0., 5.), (0., 0.)), line((10., 0.), (0., 5.))], 0.01);
        assert_eq!((v.len(), v[0].closed, v[0].nodes.len()), (1, true, 3));
    }
}
