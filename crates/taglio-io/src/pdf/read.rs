use super::color::Space;
use super::lex::{Lexer, Token};
use super::{MAX_STREAM, PT_MM, images};
use crate::build::{Builder, OpKind, Rgb, guard};
use crate::pen::Pen;
use crate::*;
use lopdf::{Dictionary, Document, Object, ObjectId, Stream};
use std::collections::{BTreeMap, BTreeSet};
use taglio_document::Shape;
use taglio_geometry::{Affine, PathData, Point, Rect};

const MAX_FORMS: u32 = 24;
const MAX_OPERATORS: usize = 20_000_000;
const MAX_STATES: usize = 1000;

#[derive(Clone)]
struct State {
    m: Affine,
    fill: (Space, Rgb),
    stroke: (Space, Rgb),
    /// Bounds of the clipping region in millimetres, and whether it is just that rectangle.
    clip: Rect,
    boxy: bool,
    invisible_text: bool,
}
struct Reader<'a, 'o, 'p> {
    doc: &'a Document,
    b: Builder,
    hidden_layers: BTreeSet<ObjectId>,
    /// Images used more than once are decoded once.
    seen: BTreeMap<(ObjectId, Rgb), Option<(taglio_document::ResourceId, bool)>>,
    texts: usize,
    ops: usize,
    progress: &'o mut Progress<'p>,
    top: f64,
    stem: String,
}

fn load(bytes: &[u8]) -> Result<Document> {
    use lopdf::Error as E;
    let doc = match Document::load_mem_with_options(bytes, lopdf::LoadOptions::with_max_decompressed_size(MAX_STREAM)) {
        Ok(d) => d,
        Err(E::InvalidPassword | E::Decryption(_) | E::UnsupportedSecurityHandler(_)) => return Err(IoError::Encrypted),
        Err(e) => return Err(malformed("PDF", e)),
    };
    if doc.is_encrypted() || doc.was_encrypted() || doc.trailer.has(b"Encrypt") {
        return Err(IoError::Encrypted);
    }
    Ok(doc)
}
/// Page attribute, looked up in the parents when the page does not have it.
fn inherited<'a>(doc: &'a Document, page: &'a Dictionary, key: &[u8]) -> Option<&'a Object> {
    let mut d = page;
    for _ in 0..64 {
        if let Ok(o) = d.get_deref(key, doc) {
            return Some(o);
        }
        d = d.get_deref(b"Parent", doc).ok()?.as_dict().ok()?;
    }
    None
}
fn numbers(o: &Object, doc: &Document) -> Option<Vec<f64>> {
    o.as_array().ok()?.iter().map(|o| doc.dereference(o).ok()?.1.as_float_f64().ok()).collect()
}
fn rect(o: Option<&Object>, doc: &Document) -> Option<Rect> {
    let v = numbers(o?, doc)?;
    let r = Rect::from_points((*v.first()?, *v.get(1)?), (*v.get(2)?, *v.get(3)?));
    (r.width() > 1e-6 && r.height() > 1e-6 && r.width() < 1e7 && r.height() < 1e7).then_some(r)
}
fn matrix(o: Option<&Object>, doc: &Document) -> Affine {
    let v = o.and_then(|o| numbers(o, doc)).and_then(|v| <[f64; 6]>::try_from(v).ok());
    v.map_or(Affine::IDENTITY, Affine::new)
}

pub(super) fn import(bytes: &[u8], o: &ImportOptions, format: &str, progress: &mut Progress<'_>) -> Result<Imported> {
    tick(progress, 0.0)?;
    let doc = guard("PDF", || load(bytes))?;
    tick(progress, 0.2)?;
    guard("PDF", || page(&doc, o, format, progress))
}
fn page(doc: &Document, o: &ImportOptions, format: &str, progress: &mut Progress<'_>) -> Result<Imported> {
    let pages = doc.get_pages();
    if pages.is_empty() {
        return Err(malformed("PDF", "it has no pages"));
    }
    let id = *pages
        .get(&o.page)
        .ok_or_else(|| IoError::Invalid(format!("page {} does not exist; the document has {} page(s)", o.page, pages.len())))?;
    let page = doc.get_dictionary(id).map_err(|e| malformed("PDF", e))?;
    let mut b = Builder::new();
    if pages.len() > 1 {
        b.warn.add(format!("page {} of {} was imported; choose another page in the import options", o.page, pages.len()));
    }
    let media = rect(inherited(doc, page, b"MediaBox"), doc).unwrap_or_else(|| {
        b.warn.add("the page states no valid size; US Letter was assumed");
        Rect::new(0.0, 0.0, 612.0, 792.0)
    });
    let crop = rect(inherited(doc, page, b"CropBox"), doc)
        .map(|c| c.intersect(media))
        .filter(|c| c.width() > 1e-6 && c.height() > 1e-6)
        .unwrap_or(media);
    let unit = page.get_deref(b"UserUnit", doc).ok().and_then(|u| u.as_float_f64().ok()).filter(|u| *u > 0.0 && *u < 1e6).unwrap_or(1.0);
    let turn = inherited(doc, page, b"Rotate").and_then(|r| r.as_float_f64().ok()).unwrap_or(0.0).rem_euclid(360.0);
    let (w, h) = (crop.width(), crop.height());
    let (rot, size) = match turn as i64 {
        90 => (Affine::new([0.0, -1.0, 1.0, 0.0, 0.0, w]), (h, w)),
        180 => (Affine::new([-1.0, 0.0, 0.0, -1.0, w, h]), (w, h)),
        270 => (Affine::new([0.0, 1.0, -1.0, 0.0, h, 0.0]), (h, w)),
        _ => (Affine::IDENTITY, (w, h)),
    };
    let k = PT_MM * unit;
    let m = Affine::scale(k) * rot * Affine::translate((-crop.x0, -crop.y0));
    b.project.workspace = (size.0 * k, size.1 * k);

    // Content may be one stream or several that belong together.
    let mut content = vec![];
    let list = match page.get_deref(b"Contents", doc) {
        Ok(Object::Array(a)) => a.iter().collect(),
        Ok(o) => vec![o],
        Err(_) => vec![],
    };
    for c in list {
        let part = doc.dereference(c).ok().and_then(|o| o.1.as_stream().ok()).map(|s| s.get_plain_content_with_limit(MAX_STREAM));
        match part {
            Some(Ok(v)) if content.len() + v.len() <= MAX_STREAM => {
                content.extend(v);
                content.push(b'\n');
            }
            Some(Ok(_)) => return Err(IoError::TooLarge("the page content is too long".into())),
            _ => b.warn.add("a damaged part of the page was left out"),
        }
    }
    tick(progress, 0.3)?;
    let hidden_layers = hidden(doc);
    if !hidden_layers.is_empty() {
        b.warn.add("content on hidden layers was left out");
    }
    let empty = Dictionary::new();
    let resources = inherited(doc, page, b"Resources").and_then(|o| o.as_dict().ok()).unwrap_or(&empty);
    let mut r = Reader {
        doc,
        b,
        hidden_layers,
        seen: BTreeMap::new(),
        texts: 0,
        ops: 0,
        progress,
        top: 0.0,
        stem: o.file_name.clone().unwrap_or_else(|| "document".into()),
    };
    let black = (Space::Gray, [0; 3]);
    let state = State {
        m,
        fill: black.clone(),
        stroke: black,
        clip: Rect::new(0.0, 0.0, size.0 * k, size.1 * k),
        boxy: true,
        invisible_text: false,
    };
    let shapes = r.run(&content, &[resources], state, 0)?;
    let made_by_illustrator = page.get_deref(b"PieceInfo", doc).ok().and_then(|p| p.as_dict().ok()).is_some_and(|p| p.has(b"Illustrator"));
    if shapes.is_empty() && r.texts > 0 && made_by_illustrator {
        return Err(IoError::Unsupported {
            format: "this Illustrator file".into(),
            reason: "it was saved without its PDF part. Open it in Illustrator and save it again with \"Create PDF Compatible File\" switched on, or save it as SVG or PDF".into(),
        });
    }
    let texts = r.texts;
    r.b.warn.add_n("text was left out; convert it to outlines in the original application", texts);
    for s in shapes {
        r.b.add(Some(s));
    }
    Ok(r.b.finish(format))
}
/// Optional content groups that are off in the default configuration.
fn hidden(doc: &Document) -> BTreeSet<ObjectId> {
    let off = || -> Option<BTreeSet<ObjectId>> {
        let oc = doc.catalog().ok()?.get_deref(b"OCProperties", doc).ok()?.as_dict().ok()?;
        let d = oc.get_deref(b"D", doc).ok()?.as_dict().ok()?;
        let ids = |d: &Dictionary, k: &[u8]| -> BTreeSet<ObjectId> {
            d.get_deref(k, doc)
                .ok()
                .and_then(|o| o.as_array().ok())
                .map(|a| a.iter().filter_map(|o| o.as_reference().ok()).collect())
                .unwrap_or_default()
        };
        let base_off = d.get_deref(b"BaseState", doc).ok().and_then(|o| o.as_name().ok()) == Some(b"OFF");
        let mut v = if base_off { ids(oc, b"OCGs") } else { ids(d, b"OFF") };
        if base_off {
            ids(d, b"ON").iter().for_each(|i| {
                v.remove(i);
            });
        }
        Some(v)
    };
    off().unwrap_or_default()
}

impl<'a> Reader<'a, '_, '_> {
    fn lookup(&self, resources: &[&'a Dictionary], kind: &[u8], name: &[u8]) -> Option<&'a Object> {
        resources.iter().find_map(|r| r.get_deref(kind, self.doc).ok()?.as_dict().ok()?.get(name).ok())
    }
    fn is_hidden(&self, oc: &Object) -> bool {
        if oc.as_reference().is_ok_and(|id| self.hidden_layers.contains(&id)) {
            return true;
        }
        // A membership dictionary is visible when any of its groups is (the default policy).
        let Ok((_, Object::Dictionary(d))) = self.doc.dereference(oc) else { return false };
        match d.get(b"OCGs") {
            Ok(Object::Reference(id)) => self.hidden_layers.contains(id),
            Ok(Object::Array(a)) if !a.is_empty() => a.iter().all(|o| o.as_reference().is_ok_and(|id| self.hidden_layers.contains(&id))),
            _ => false,
        }
    }
    /// Is the drawn area visible? Warns when clipping cuts through it.
    fn visible(&mut self, b: Option<Rect>, s: &State) -> bool {
        let Some(b) = b else { return false };
        let c = s.clip.inflate(0.05, 0.05);
        if b.x1 < c.x0 || b.x0 > c.x1 || b.y1 < c.y0 || b.y0 > c.y1 {
            self.b.warn.add("something completely outside the page or its clipping area was left out");
            return false;
        }
        if !s.boxy || b.x0 < c.x0 || b.x1 > c.x1 || b.y0 < c.y0 || b.y1 > c.y1 {
            self.b.warn.add("clipping was ignored; the complete shape or image was imported");
        }
        true
    }
    fn run(&mut self, content: &[u8], resources: &[&'a Dictionary], start: State, depth: u32) -> Result<Vec<Shape>> {
        let mut lex = Lexer::new(content);
        let mut out = vec![];
        let mut s = start;
        let mut saved: Vec<State> = vec![];
        let mut v: Vec<Object> = vec![];
        let mut pen = Pen::default();
        let mut clip = false;
        // Marked content: true for each open block that hides its content.
        let mut marks: Vec<bool> = vec![];
        while let Some(t) = lex.next() {
            let op = match t {
                Token::Operand(o) => {
                    // More operands than any operator takes means damage; keep the last ones.
                    if v.len() > 64 {
                        v.remove(0);
                    }
                    v.push(o);
                    continue;
                }
                Token::InlineImage(i) => {
                    if !marks.contains(&true) {
                        let shape = self.image(&i, None, resources, &s);
                        out.extend(shape);
                    }
                    v.clear();
                    continue;
                }
                Token::Op(o) => o,
            };
            self.ops += 1;
            if self.ops > MAX_OPERATORS {
                return Err(IoError::TooLarge(format!("the page has more than {MAX_OPERATORS} drawing instructions")));
            }
            if depth == 0 {
                self.top = lex.at as f64 / content.len().max(1) as f64;
            }
            if self.ops % 256 == 1 {
                tick(self.progress, 0.3 + 0.7 * self.top)?;
            }
            let n: Vec<f64> = v.iter().filter_map(|o| o.as_float_f64().ok()).collect();
            let name = v.iter().rev().find_map(|o| o.as_name().ok());
            let p = |i: usize, s: &State| s.m * Point::new(n[i], n[i + 1]);
            let shown = !marks.contains(&true);
            match (&op[..], n.len()) {
                (b"q", _) => {
                    if saved.len() < MAX_STATES {
                        saved.push(s.clone());
                    }
                }
                (b"Q", _) => {
                    if let Some(o) = saved.pop() {
                        s = o;
                    }
                }
                (b"cm", 6..) => s.m *= Affine::new([n[0], n[1], n[2], n[3], n[4], n[5]]),
                (b"m", 2..) => pen.move_to(p(0, &s)),
                (b"l", 2..) => pen.line_to(p(0, &s)),
                (b"c", 6..) => pen.cubic_to(p(0, &s), p(2, &s), p(4, &s)),
                (b"v", 4..) => {
                    let a = pen.current().unwrap_or(p(0, &s));
                    pen.cubic_to(a, p(0, &s), p(2, &s));
                }
                (b"y", 4..) => pen.cubic_to(p(0, &s), p(2, &s), p(2, &s)),
                (b"h", _) => pen.close(),
                (b"re", 4..) => {
                    let (x, y, w, h) = (n[0], n[1], n[2], n[3]);
                    pen.move_to(s.m * Point::new(x, y));
                    for q in [(x + w, y), (x + w, y + h), (x, y + h)] {
                        pen.line_to(s.m * Point::from(q));
                    }
                    pen.close();
                }
                (b"W" | b"W*", _) => clip = true,
                (b"S" | b"s" | b"f" | b"F" | b"f*" | b"B" | b"B*" | b"b" | b"b*" | b"n", _) => {
                    if matches!(&op[..], b"s" | b"b" | b"b*") {
                        pen.close();
                    }
                    let mut path = std::mem::take(&mut pen).finish();
                    let fill = matches!(op[0], b'f' | b'F' | b'B' | b'b');
                    let stroke = matches!(op[0], b'S' | b's' | b'B' | b'b');
                    if fill && !stroke {
                        // Filling closes every subpath.
                        path.contours.iter_mut().filter(|c| c.nodes.len() > 2).for_each(|c| c.closed = true);
                    }
                    let bounds = path.bounds();
                    if (fill || stroke) && shown && !path.is_empty() && self.visible(bounds, &s) {
                        for (on, space) in [(fill, &s.fill.0), (stroke, &s.stroke.0)] {
                            if on && matches!(space, Space::Pattern) {
                                self.b.warn.add("a pattern or gradient was replaced by plain gray");
                            }
                        }
                        let path = crate::arcs::recover(&path);
                        if fill && !op.ends_with(b"*") && crate::build::overlapping_same_direction(&path) {
                            self.b.warn.add("a shape has overlapping parts that would be filled in the original but become holes; weld it before filling");
                        }
                        out.extend(self.b.painted(path, fill.then_some(s.fill.1), stroke.then_some(s.stroke.1), ""));
                    }
                    if clip {
                        self.clip(&path, &mut s);
                        clip = false;
                    }
                }
                (b"g", 1..) => s.fill = (Space::Gray, Space::Gray.rgb(&n)),
                (b"G", 1..) => s.stroke = (Space::Gray, Space::Gray.rgb(&n)),
                (b"rg", 3..) => s.fill = (Space::Rgb, Space::Rgb.rgb(&n)),
                (b"RG", 3..) => s.stroke = (Space::Rgb, Space::Rgb.rgb(&n)),
                (b"k", 4..) => s.fill = (Space::Cmyk, Space::Cmyk.rgb(&n)),
                (b"K", 4..) => s.stroke = (Space::Cmyk, Space::Cmyk.rgb(&n)),
                (b"cs" | b"CS", _) => {
                    let space = name.and_then(|k| Space::parse(&Object::Name(k.to_vec()), resources, self.doc, 0)).unwrap_or_else(|| {
                        self.b.warn.add("an unknown colour space was read as gray");
                        Space::Gray
                    });
                    if space.is_rough() && !matches!(space, Space::Pattern) {
                        self.b.warn.add("a special colour space was converted to approximate grays");
                    }
                    let c = (space.clone(), space.initial());
                    if op[0] == b'c' { s.fill = c } else { s.stroke = c }
                }
                (b"sc" | b"scn", _) => s.fill.1 = s.fill.0.rgb(&n),
                (b"SC" | b"SCN", _) => s.stroke.1 = s.stroke.0.rgb(&n),
                (b"gs", _) => {
                    let g = name
                        .and_then(|k| self.lookup(resources, b"ExtGState", k))
                        .and_then(|o| self.doc.dereference(o).ok()?.1.as_dict().ok());
                    if let Some(g) = g {
                        self.graphics_state(g);
                    }
                }
                (b"sh", _) => {
                    if shown {
                        self.b.warn.add("a shading (gradient area) was left out");
                    }
                }
                (b"d", _) => {
                    if v.first().and_then(|o| o.as_array().ok()).is_some_and(|a| !a.is_empty()) {
                        self.b.warn.add("a dashed line was imported as a continuous line");
                    }
                }
                (b"Tr", 1..) => s.invisible_text = n[0] == 3.0,
                (b"Tj" | b"TJ" | b"'" | b"\"", _) => {
                    if shown && !s.invisible_text {
                        self.texts += 1;
                    }
                }
                (b"BDC", _) => {
                    let layer = v.first().and_then(|o| o.as_name().ok()) == Some(b"OC");
                    let hide = layer
                        && v.len() > 1
                        && name.and_then(|k| self.lookup(resources, b"Properties", k)).is_some_and(|o| self.is_hidden(o));
                    if marks.len() < MAX_STATES {
                        marks.push(hide);
                    }
                }
                (b"BMC", _) => {
                    if marks.len() < MAX_STATES {
                        marks.push(false);
                    }
                }
                (b"EMC", _) => {
                    marks.pop();
                }
                (b"Do", _) => {
                    if let Some(k) = name.filter(|_| shown) {
                        let k = k.to_vec();
                        out.extend(self.object(&k, resources, &s, depth)?);
                    }
                }
                _ => {}
            }
            v.clear();
        }
        Ok(out)
    }
    fn clip(&mut self, path: &PathData, s: &mut State) {
        let b = path.bounds().unwrap_or(Rect::ZERO);
        // An axis-parallel rectangle covers its bounds completely.
        let area: f64 = path.contours.iter().map(|c| c.signed_area().abs()).sum();
        s.boxy &= path.contours.len() == 1 && (area - b.area()).abs() <= 1e-6 * b.area().max(1.0);
        let c = s.clip.intersect(b);
        s.clip = if c.x1 < c.x0 || c.y1 < c.y0 { Rect::new(b.x0, b.y0, b.x0, b.y0) } else { c };
    }
    fn graphics_state(&mut self, g: &Dictionary) {
        let get = |k: &[u8]| g.get_deref(k, self.doc).ok();
        let partial = |k: &[u8]| get(k).and_then(|o| o.as_float_f64().ok()).is_some_and(|v| v < 0.999);
        let special = |k: &[u8], plain: &[&[u8]]| get(k).is_some_and(|o| !o.as_name().is_ok_and(|n| plain.contains(&n)));
        if partial(b"ca") || partial(b"CA") {
            self.b.warn.add("transparency was ignored");
        }
        if special(b"SMask", &[b"None"]) {
            self.b.warn.add("a soft mask was ignored");
        }
        if special(b"BM", &[b"Normal", b"Compatible"]) {
            self.b.warn.add("a blend mode was ignored");
        }
    }
    fn object(&mut self, name: &[u8], resources: &[&'a Dictionary], s: &State, depth: u32) -> Result<Vec<Shape>> {
        let doc = self.doc;
        let Some((id, Object::Stream(x))) = self.lookup(resources, b"XObject", name).and_then(|o| doc.dereference(o).ok()) else {
            self.b.warn.add("a missing or damaged object was left out");
            return Ok(vec![]);
        };
        if x.dict.get(b"OC").is_ok_and(|o| self.is_hidden(o)) {
            return Ok(vec![]);
        }
        match x.dict.get_deref(b"Subtype", doc).ok().and_then(|o| o.as_name().ok()) {
            Some(b"Image") => Ok(self.image(x, id, resources, s).into_iter().collect()),
            Some(b"Form") => {
                if depth >= MAX_FORMS {
                    self.b.warn.add("nested content that is too deep or contains itself was cut off");
                    return Ok(vec![]);
                }
                let Ok(content) = x.get_plain_content_with_limit(MAX_STREAM) else {
                    self.b.warn.add("a missing or damaged object was left out");
                    return Ok(vec![]);
                };
                let mut inner = s.clone();
                inner.m *= matrix(x.dict.get_deref(b"Matrix", doc).ok(), doc);
                if let Some(b) = rect(x.dict.get_deref(b"BBox", doc).ok(), doc) {
                    let edge = PathData::rect(b, 0.0).transformed(inner.m);
                    self.clip(&edge, &mut inner);
                }
                // Old files rely on the resources of the page.
                let mut all: Vec<&Dictionary> =
                    x.dict.get_deref(b"Resources", doc).ok().and_then(|o| o.as_dict().ok()).into_iter().collect();
                all.extend(resources.iter().take(4));
                let v = self.run(&content, &all, inner, depth + 1)?;
                Ok(self.b.group("", v).into_iter().collect())
            }
            _ => {
                self.b.warn.add("an embedded PostScript object was left out");
                Ok(vec![])
            }
        }
    }
    fn image(&mut self, x: &Stream, id: Option<ObjectId>, resources: &[&'a Dictionary], s: &State) -> Option<Shape> {
        let b = s.m.transform_rect_bbox(Rect::new(0.0, 0.0, 1.0, 1.0));
        if !self.visible(Some(b), s) {
            return None;
        }
        let key = id.map(|i| (i, s.fill.1));
        let known = key.and_then(|k| self.seen.get(&k).copied());
        let res = known.unwrap_or_else(|| {
            let r = match images::decode(x, resources, self.doc, s.fill.1, 0) {
                Ok(p) => {
                    let name = format!("{} image {}.{}", self.stem, self.seen.len() + 1, p.ext);
                    Some((self.b.resource(name, None, p.bytes), p.rough))
                }
                Err(e) => {
                    self.b.warn.add(format!("an image was left out: {e}"));
                    None
                }
            };
            if let Some(k) = key {
                self.seen.insert(k, r);
            }
            r
        });
        let (res, rough) = res?;
        if rough {
            self.b.warn.add("the colours of an image are approximate");
        }
        let op = self.b.op([0; 3], OpKind::Image, "Image");
        self.b.bitmap(res, s.m, op, "")
    }
}
