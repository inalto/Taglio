//! AutoCAD 2004 (AC1018) text DXF: the oldest version with true colours. All tables, blocks and
//! dictionaries that AutoCAD insists on are written.
use super::nearest_aci;
use crate::build::Rgb;
use crate::emit::{self, Node};
use crate::*;
use std::fmt::{Display, Write as _};
use taglio_document::OperationId;
use taglio_geometry::{Contour, PathData, Point, Segment};

/// Output with running object handles.
struct Out {
    s: String,
    next: u32,
}
impl Out {
    fn t(&mut self, code: i32, v: impl Display) -> &mut Self {
        let _ = write!(self.s, "{code:>3}\n{v}\n");
        self
    }
    fn f(&mut self, code: i32, v: f64) -> &mut Self {
        // Nine decimals: far below any machine's step, and round-trips as exact as needed.
        let s = format!("{v:.9}");
        let s = s.trim_end_matches('0');
        let s = if s.ends_with('.') { format!("{s}0") } else { s.to_owned() };
        self.t(code, if s == "-0.0" { "0.0" } else { &s })
    }
    fn p(&mut self, code: i32, p: Point) -> &mut Self {
        self.f(code, p.x).f(code + 10, p.y).f(code + 20, 0.0)
    }
    fn handle(&mut self) -> String {
        self.next += 1;
        format!("{:X}", self.next)
    }
    fn section(&mut self, name: &str) -> &mut Self {
        self.t(0, "SECTION").t(2, name)
    }
    /// Start a symbol table; returns its handle.
    fn table(&mut self, name: &str, n: usize) -> String {
        let h = self.handle();
        self.t(0, "TABLE").t(2, name).t(5, &h).t(330, 0).t(100, "AcDbSymbolTable").t(70, n);
        h
    }
    fn row(&mut self, kind: &str, class: &str, owner: &str, name: &str) -> String {
        let h = self.handle();
        self.t(0, kind)
            .t(if kind == "DIMSTYLE" { 105 } else { 5 }, &h)
            .t(330, owner)
            .t(100, "AcDbSymbolTableRecord")
            .t(100, class)
            .t(2, name);
        h
    }
}
/// Characters that layer names may not contain are replaced; names stay unique.
fn layer_name(name: &str, used: &mut Vec<String>) -> String {
    let clean: String =
        name.trim().chars().take(200).map(|c| if c.is_control() || "<>/\\\":;?*|=`,".contains(c) { '_' } else { c }).collect();
    let clean = if clean.is_empty() { "Layer".to_owned() } else { clean };
    let mut n = clean.clone();
    let mut k = 2;
    while used.iter().any(|u| u.eq_ignore_ascii_case(&n)) || n == "0" {
        n = format!("{clean}_{k}");
        k += 1;
    }
    used.push(n.clone());
    // Before AutoCAD 2007 other characters are written as escapes.
    n.chars()
        .map(|c| if c.is_ascii() { c.to_string() } else { c.encode_utf16(&mut [0; 2]).iter().map(|u| format!("\\U+{u:04X}")).collect() })
        .collect()
}

pub(super) fn export(p: &Project, r: &Resolver<'_>, o: &ExportOptions, progress: &mut Progress<'_>) -> Result<Exported> {
    let mut d = emit::collect(p, r, o, false, progress)?;
    let mut layers: Vec<(Option<OperationId>, String, Rgb)> = vec![];
    let mut used = vec![];
    let mut items: Vec<(usize, &PathData)> = vec![];
    let mut filled = false;
    for n in d.leaves() {
        let Node::Path(i) = n else { continue };
        let id = i.op.map(|o| o.id);
        let k = layers.iter().position(|l| l.0 == id).unwrap_or_else(|| {
            layers.push((id, layer_name(i.op.map_or("Unassigned", |o| &o.name), &mut used), i.color));
            layers.len() - 1
        });
        filled |= i.fill;
        items.push((k, &i.path));
    }
    if items.is_empty() {
        return Err(IoError::Invalid("there is nothing to export: DXF can only hold paths, and the design has none".into()));
    }
    let mut w = Out { s: String::new(), next: 0x20 };
    let bounds = d.bounds().unwrap_or_default();

    // Entities first: the header needs the highest handle.
    let (model, paper) = ("1F".to_owned(), "1E".to_owned());
    let total = items.len();
    for (n, (k, path)) in items.iter().enumerate() {
        if n % 64 == 0 {
            tick(progress, 0.6 + 0.35 * n as f64 / total as f64)?;
        }
        for c in path.contours.iter().filter(|c| c.nodes.len() > 1) {
            entity(&mut w, c, &layers[*k].1, &model, o);
        }
    }
    let entities = std::mem::take(&mut w.s);

    w.section("TABLES");
    let t = w.table("VPORT", 1);
    w.row("VPORT", "AcDbViewportTableRecord", &t, "*Active");
    let (size, mid) = (bounds.height().max(bounds.width()).max(10.0), bounds.center());
    w.t(70, 0)
        .f(10, 0.0)
        .f(20, 0.0)
        .f(11, 1.0)
        .f(21, 1.0)
        .f(12, mid.x)
        .f(22, mid.y)
        .f(13, 0.0)
        .f(23, 0.0)
        .f(14, 10.0)
        .f(24, 10.0)
        .f(15, 10.0)
        .f(25, 10.0);
    w.p(16, Point::ZERO).f(36, 1.0).p(17, Point::ZERO).f(40, size * 1.1).f(41, 1.5).f(42, 50.0).f(43, 0.0).f(44, 0.0).f(50, 0.0).f(51, 0.0);
    w.t(71, 0).t(72, 100).t(73, 1).t(74, 3).t(75, 0).t(76, 0).t(77, 0).t(78, 0).t(0, "ENDTAB");
    let t = w.table("LTYPE", 3);
    for (name, text) in [("ByBlock", ""), ("ByLayer", ""), ("Continuous", "Solid line")] {
        w.row("LTYPE", "AcDbLinetypeTableRecord", &t, name);
        w.t(70, 0).t(3, text).t(72, 65).t(73, 0).f(40, 0.0);
    }
    w.t(0, "ENDTAB");
    let t = w.table("LAYER", layers.len() + 1);
    let zero = (None, "0".to_owned(), [0; 3]);
    for (_, name, color) in std::iter::once(&zero).chain(&layers) {
        w.row("LAYER", "AcDbLayerTableRecord", &t, name);
        w.t(70, 0).t(62, nearest_aci(*color));
        w.t(420, (color[0] as u32) << 16 | (color[1] as u32) << 8 | color[2] as u32).t(6, "Continuous").t(370, -3).t(390, "F");
    }
    w.t(0, "ENDTAB");
    let t = w.table("STYLE", 1);
    w.row("STYLE", "AcDbTextStyleTableRecord", &t, "Standard");
    w.t(70, 0).f(40, 0.0).f(41, 1.0).f(50, 0.0).t(71, 0).f(42, 2.5).t(3, "txt").t(4, "").t(0, "ENDTAB");
    for name in ["VIEW", "UCS"] {
        w.table(name, 0);
        w.t(0, "ENDTAB");
    }
    let t = w.table("APPID", 1);
    w.row("APPID", "AcDbRegAppTableRecord", &t, "ACAD");
    w.t(70, 0).t(0, "ENDTAB");
    let t = w.table("DIMSTYLE", 1);
    w.t(100, "AcDbDimStyleTable");
    w.row("DIMSTYLE", "AcDbDimStyleTableRecord", &t, "Standard");
    w.t(70, 0).t(0, "ENDTAB");
    let t = w.table("BLOCK_RECORD", 2);
    let spaces = [("*Model_Space", &model), ("*Paper_Space", &paper)];
    for (name, h) in spaces {
        w.t(0, "BLOCK_RECORD").t(5, h).t(330, &t).t(100, "AcDbSymbolTableRecord").t(100, "AcDbBlockTableRecord").t(2, name);
    }
    w.t(0, "ENDTAB").t(0, "ENDSEC").section("BLOCKS");
    for (name, owner) in spaces {
        let (a, b) = (w.handle(), w.handle());
        w.t(0, "BLOCK").t(5, a).t(330, owner).t(100, "AcDbEntity");
        if name == "*Paper_Space" {
            w.t(67, 1);
        }
        w.t(8, "0").t(100, "AcDbBlockBegin").t(2, name).t(70, 0).p(10, Point::ZERO).t(3, name).t(1, "");
        w.t(0, "ENDBLK").t(5, b).t(330, owner).t(100, "AcDbEntity");
        if name == "*Paper_Space" {
            w.t(67, 1);
        }
        w.t(8, "0").t(100, "AcDbBlockEnd");
    }
    w.t(0, "ENDSEC").section("ENTITIES");
    w.s.push_str(&entities);
    w.t(0, "ENDSEC").section("OBJECTS");
    // Root dictionary with the group table and the plot style that layers refer to.
    w.t(0, "DICTIONARY")
        .t(5, "C")
        .t(330, 0)
        .t(100, "AcDbDictionary")
        .t(281, 1)
        .t(3, "ACAD_GROUP")
        .t(350, "D")
        .t(3, "ACAD_PLOTSTYLENAME")
        .t(350, "E");
    w.t(0, "DICTIONARY").t(5, "D").t(330, "C").t(100, "AcDbDictionary").t(281, 1);
    w.t(0, "ACDBDICTIONARYWDFLT")
        .t(5, "E")
        .t(330, "C")
        .t(100, "AcDbDictionary")
        .t(281, 1)
        .t(3, "Normal")
        .t(350, "F")
        .t(100, "AcDbDictionaryWithDefault")
        .t(340, "F");
    w.t(0, "ACDBPLACEHOLDER").t(5, "F").t(330, "E").t(0, "ENDSEC").t(0, "EOF");

    let mut h = Out { s: String::new(), next: 0 };
    let seed = format!("{:X}", w.next + 1);
    h.section("HEADER").t(9, "$ACADVER").t(1, "AC1018").t(9, "$DWGCODEPAGE").t(3, "ANSI_1252").t(9, "$INSBASE").p(10, Point::ZERO);
    h.t(9, "$EXTMIN").p(10, bounds.origin()).t(9, "$EXTMAX").p(10, Point::new(bounds.x1, bounds.y1));
    h.t(9, "$INSUNITS")
        .t(70, 4)
        .t(9, "$MEASUREMENT")
        .t(70, 1)
        .t(9, "$HANDSEED")
        .t(5, seed)
        .t(0, "ENDSEC")
        .section("CLASSES")
        .t(0, "ENDSEC");
    h.s.push_str(&w.s);
    if filled {
        d.warn.add("DXF has no equivalent for fill operations; filled shapes were written as outlines on their layer");
    }
    if d.counts.contains_key("groups") {
        d.warn.add("groups were dissolved");
    }
    Ok(Exported { bytes: h.s.into_bytes(), report: d.report("dxf") })
}

fn entity(w: &mut Out, c: &Contour, layer: &str, model: &str, o: &ExportOptions) {
    let curved = c.segments().any(|s| matches!(s.1, Segment::Cubic { .. }));
    let start = |w: &mut Out, kind: &str, class: &str| {
        let h = w.handle();
        w.t(0, kind).t(5, h).t(330, model).t(100, "AcDbEntity").t(8, layer).t(100, class);
    };
    if curved && o.dxf_curves == DxfCurves::Splines {
        // One spline for the whole contour keeps it in one piece: straight parts and arcs become
        // cubics as well, joined by knots of full multiplicity.
        let mut pts = vec![c.nodes[0].p];
        for (a, s, b) in c.segments() {
            for (c1, c2, e) in s.to_cubics(a, b) {
                pts.extend([c1, c2, e]);
            }
        }
        let pieces = (pts.len() - 1) / 3;
        start(w, "SPLINE", "AcDbSpline");
        w.f(210, 0.0).f(220, 0.0).f(230, 1.0).t(70, 8 + u8::from(c.closed)).t(71, 3).t(72, pts.len() + 4).t(73, pts.len()).t(74, 0);
        w.f(42, 1e-9).f(43, 1e-9);
        w.f(40, 0.0);
        for k in 0..=pieces {
            for _ in 0..3 {
                w.f(40, k as f64);
            }
        }
        w.f(40, pieces as f64);
        for p in pts {
            w.p(10, p);
        }
        return;
    }
    let mut v: Vec<(Point, f64)> = vec![];
    for (a, s, b) in c.segments() {
        match s {
            Segment::Line => v.push((a, 0.0)),
            Segment::Arc { bulge } => v.push((a, bulge)),
            Segment::Cubic { .. } => {
                v.push((a, 0.0));
                let mut f = vec![];
                s.flatten_into(a, b, o.tolerance, &mut f);
                f.pop();
                v.extend(f.into_iter().map(|p| (p, 0.0)));
            }
        }
    }
    if !c.closed {
        v.extend(c.nodes.last().map(|n| (n.p, 0.0)));
    }
    start(w, "LWPOLYLINE", "AcDbPolyline");
    w.t(90, v.len()).t(70, u8::from(c.closed)).f(43, 0.0);
    for (p, b) in v {
        w.f(10, p.x).f(20, p.y);
        if b != 0.0 {
            // More digits: the bulge scales with the radius.
            w.t(42, format!("{b:.15}"));
        }
    }
}
