//! SVG through usvg, which resolves styles, units, `use`, markers and text. Export writes
//! millimetre-sized SVG with real arcs and embedded images.
use crate::build::{Builder, OpKind, Rgb};
use crate::emit::{self, Node, num};
use crate::pen::Pen;
use crate::*;
use std::fmt::Write as _;
use std::sync::OnceLock;
use taglio_document::{Shape, ShapeKind};
use taglio_geometry::{Affine, Point, Rect, Segment};
use usvg::roxmltree;
use usvg::tiny_skia_path::PathSegment;

const PX_MM: f64 = 25.4 / 96.0;
/// Element nesting; deeper files are refused instead of exhausting the stack.
const MAX_NESTING: u32 = 200;

pub struct Svg;
impl Translator for Svg {
    fn info(&self) -> FormatInfo {
        FormatInfo {
            id: "svg",
            name: "SVG",
            extensions: &["svg", "svgz"],
            read: Support::Partial("static content; clipping, masks, filters and gradients are not applied"),
            write: Support::Full,
            geometry: "curves are kept, circles become arcs; coordinates have single precision",
            text: "becomes paths, using the installed fonts when reading",
            images: "embedded; linked files are read from the folder of the drawing",
            colors: "one operation per colour, separate for fills and strokes",
            units: "physical size and viewBox are honoured, 96 px per inch",
        }
    }
    fn detect(&self, b: &[u8]) -> Match {
        if b.starts_with(&[0x1F, 0x8B]) {
            return Match::Maybe;
        }
        let head = String::from_utf8_lossy(&b[..b.len().min(8192)]);
        let head = head.trim_start_matches(['\u{feff}', ' ', '\t', '\r', '\n']);
        if head.starts_with('<') && (head.contains("<svg") || head.contains(":svg")) { Match::Sure } else { Match::No }
    }
    fn import(&self, bytes: &[u8], o: &ImportOptions, progress: &mut Progress<'_>) -> Result<Imported> {
        import(bytes, o, progress)
    }
    fn export(&self, p: &Project, r: &Resolver<'_>, o: &ExportOptions, progress: &mut Progress<'_>) -> Result<Exported> {
        export(p, r, o, progress)
    }
}

fn fonts() -> &'static usvg::FontdbResolver {
    // Scanning the font folders takes a moment; do it once and only when text is found.
    static FONTS: OnceLock<usvg::FontdbResolver> = OnceLock::new();
    FONTS.get_or_init(|| {
        usvg::FontdbResolver::new(|| {
            let mut db = usvg::fontdb::Database::new();
            db.load_system_fonts();
            stand_ins(&mut db);
            db
        })
    })
}
/// The general families stand for Windows fonts at first, also where these are missing, and text in a font
/// that is not installed would then disappear.
fn stand_ins(db: &mut usvg::fontdb::Database) {
    use usvg::fontdb::{Family, Style};
    const SERIF: &[&str] = &["Times New Roman", "Times", "Liberation Serif", "Nimbus Roman", "DejaVu Serif", "Noto Serif"];
    const SANS: &[&str] = &["Arial", "Helvetica", "Liberation Sans", "Nimbus Sans", "DejaVu Sans", "Noto Sans", "Cantarell"];
    const MONO: &[&str] = &["Courier New", "Courier", "Liberation Mono", "Nimbus Mono PS", "DejaVu Sans Mono", "Noto Sans Mono"];
    let missing = |f: Family<'_>| {
        let name = db.family_name(&f);
        !db.faces().any(|x| x.families.iter().any(|n| n.0 == name))
    };
    let find = |list: &[&str]| {
        let has = |name: &str| db.faces().any(|x| x.style == Style::Normal && x.families.iter().any(|n| n.0 == name));
        list.iter().find(|n| has(n)).map(|n| (*n).to_owned())
    };
    let any = || find(SERIF).or_else(|| find(SANS)).or_else(|| db.faces().next().map(|f| f.families[0].0.clone()));
    let serif = missing(Family::Serif).then(any).flatten();
    let sans = missing(Family::SansSerif).then(|| find(SANS).or_else(any)).flatten();
    let mono = missing(Family::Monospace).then(|| find(MONO).or_else(any)).flatten();
    if let Some(n) = serif {
        db.set_serif_family(n);
    }
    if let Some(n) = sans {
        db.set_sans_serif_family(n);
    }
    if let Some(n) = mono {
        db.set_monospace_family(n);
    }
}
/// Unpack SVGZ with a size limit.
fn text(bytes: &[u8]) -> Result<String> {
    if !bytes.starts_with(&[0x1F, 0x8B]) {
        return Ok(crate::build::decode_text(bytes));
    }
    use std::io::Read;
    const LIMIT: u64 = 256 << 20;
    let mut v = vec![];
    flate2::read::GzDecoder::new(bytes)
        .take(LIMIT + 1)
        .read_to_end(&mut v)
        .map_err(|e| malformed("SVG", format!("compressed content: {e}")))?;
    if v.len() as u64 > LIMIT {
        return Err(IoError::TooLarge(format!("the unpacked SVG is larger than {} MiB", LIMIT >> 20)));
    }
    Ok(crate::build::decode_text(&v))
}
fn affine(t: usvg::Transform) -> Affine {
    Affine::new([t.sx as f64, t.ky as f64, t.kx as f64, t.sy as f64, t.tx as f64, t.ty as f64])
}

struct Reader<'a, 'p> {
    b: Builder,
    progress: &'a mut Progress<'p>,
    done: usize,
    total: usize,
    images: usize,
    texts: usize,
    stem: String,
}

fn import(bytes: &[u8], o: &ImportOptions, progress: &mut Progress<'_>) -> Result<Imported> {
    tick(progress, 0.0)?;
    let xml = text(bytes)?;
    // Element nesting is limited by usvg; its XML parser accepts the entities of plain DTDs.
    let xopt = roxmltree::ParsingOptions { allow_dtd: true, ..Default::default() };
    let doc = roxmltree::Document::parse_with_options(&xml, xopt).map_err(|e| malformed("SVG", e))?;
    if doc.root_element().tag_name().name() != "svg" {
        return Err(malformed("SVG", format!("the root element is <{}>", doc.root_element().tag_name().name())));
    }
    tick(progress, 0.1)?;
    let folder = o.source_path.as_ref().and_then(|p| p.parent()).map(Path::to_path_buf);
    let opt = usvg::Options { max_depth: MAX_NESTING, ..Default::default() };
    let data = usvg::ImageHrefResolver::default_data_resolver();
    let file = usvg::ImageHrefResolver::default_string_resolver();
    let mut res = usvg::Resolvers {
        image_href: usvg::ImageHrefResolver {
            resolve_data: Box::new(move |mime, d, opt, r| {
                // An SVG inside an SVG could nest without end.
                (mime != "image/svg+xml").then(|| data(mime, d, opt, r)).flatten()
            }),
            resolve_string: Box::new(move |href, opt, r| {
                // A drawing must not be able to pull in arbitrary files.
                let dir = folder.as_ref()?;
                let rel = Path::new(href);
                if !rel.components().all(|c| matches!(c, std::path::Component::Normal(_) | std::path::Component::CurDir)) {
                    return None;
                }
                let path = dir.join(rel);
                if path.extension().is_some_and(|e| e.eq_ignore_ascii_case("svg") || e.eq_ignore_ascii_case("svgz")) {
                    return None;
                }
                file(path.to_str()?, opt, r)
            }),
        },
        ..Default::default()
    };
    if o.system_fonts {
        res.font = fonts();
    }
    let tree = crate::build::guard("SVG", || usvg::Tree::from_xmltree(&doc, &opt, &res).map_err(|e| malformed("SVG", e)))?;
    tick(progress, 0.4)?;
    let mut r = Reader {
        b: Builder::new(),
        progress,
        done: 0,
        total: 1,
        images: 0,
        texts: 0,
        stem: o.file_name.clone().unwrap_or_else(|| "drawing".into()),
    };
    fn size(g: &usvg::Group) -> usize {
        g.children().iter().map(|n| if let usvg::Node::Group(g) = n { size(g) } else { 1 }).sum()
    }
    r.total = size(tree.root()).max(1);
    r.lost(&doc);
    let (w, h) = (tree.size().width() as f64 * PX_MM, tree.size().height() as f64 * PX_MM);
    r.b.project.workspace = (w, h);
    let page = Affine::new([PX_MM, 0.0, 0.0, -PX_MM, 0.0, h]);
    let mut shapes = r.group(tree.root(), page)?;
    // usvg wraps everything in a group for the viewBox; it means nothing to the user.
    while let [Shape { kind: ShapeKind::Group { children }, name, .. }] = &shapes[..] {
        if !name.is_empty() {
            break;
        }
        shapes = children.iter().map(|c| Shape::clone(c)).collect();
        if let Some(n) = r.b.counts.get_mut("groups") {
            *n -= 1;
        }
    }
    for s in shapes {
        r.b.add(Some(s));
    }
    // usvg drops texts for which it finds no font.
    let texts = doc.descendants().filter(|n| n.tag_name().name() == "text");
    let texts = texts.filter(|n| n.descendants().any(|t| t.is_text() && t.text().is_some_and(|t| !t.trim().is_empty()))).count();
    if texts > r.texts {
        r.b.warn.add_n(
            "a text was left out: it is hidden or no suitable font is installed; convert text to paths in the original application",
            texts - r.texts,
        );
    }
    let linked = doc.descendants().filter(|n| n.tag_name().name() == "image").count();
    if linked > r.images {
        r.b.warn.add_n(
            "an image was not imported: it is hidden, linked from outside the folder of the drawing, or of an unsupported kind",
            linked - r.images,
        );
    }
    Ok(r.b.finish("svg"))
}
fn paint(p: &usvg::Paint) -> (Rgb, bool) {
    let c = |c: usvg::Color| [c.red, c.green, c.blue];
    let stop = |s: &[usvg::Stop]| s.first().map_or([0; 3], |s| c(s.color()));
    match p {
        usvg::Paint::Color(k) => (c(*k), true),
        usvg::Paint::LinearGradient(g) => (stop(g.stops()), false),
        usvg::Paint::RadialGradient(g) => (stop(g.stops()), false),
        usvg::Paint::Pattern(_) => ([128; 3], false),
    }
}
impl Reader<'_, '_> {
    /// Warn about elements that usvg drops without telling.
    fn lost(&mut self, doc: &roxmltree::Document<'_>) {
        for n in doc.descendants().filter(|n| n.is_element()) {
            match n.tag_name().name() {
                "foreignObject" => self.b.warn.add("embedded web content (foreignObject) is not supported and was left out"),
                "animate" | "animateTransform" | "animateMotion" | "set" => self.b.warn.add("animations are ignored"),
                "script" => self.b.warn.add("scripts are ignored"),
                _ => {}
            }
        }
    }
    fn group(&mut self, g: &usvg::Group, page: Affine) -> Result<Vec<Shape>> {
        for (bad, what) in [
            (g.clip_path().is_some(), "a clipping path was ignored; the complete artwork was imported"),
            (g.mask().is_some(), "a mask was ignored; the complete artwork was imported"),
            (!g.filters().is_empty(), "a filter effect was ignored"),
            (g.blend_mode() != usvg::BlendMode::Normal, "a blend mode was ignored"),
        ] {
            if bad {
                self.b.warn.add(what);
            }
        }
        let mut out = vec![];
        for n in g.children() {
            match n {
                usvg::Node::Group(c) => {
                    let v = self.group(c, page)?;
                    out.extend(self.b.group(c.id(), v));
                }
                usvg::Node::Path(p) => {
                    self.step()?;
                    out.extend(self.path(p, page));
                }
                usvg::Node::Image(i) => {
                    self.step()?;
                    out.extend(self.image(i, page));
                }
                usvg::Node::Text(t) => {
                    self.step()?;
                    let chars = t.chunks().iter().any(|c| c.text().chars().any(|c| !c.is_whitespace()));
                    let v = self.group(t.flattened(), page)?;
                    // What gives no outlines is counted as missing at the end.
                    self.texts += usize::from(chars && !v.is_empty());
                    if !v.is_empty() {
                        self.b.count("texts");
                        self.b.warn.add("text was converted to paths with the installed fonts; compare it with the original");
                    }
                    let name = if t.id().is_empty() { t.chunks().iter().map(|c| c.text()).collect::<String>() } else { t.id().into() };
                    out.extend(self.b.group(&name, v));
                }
            }
        }
        Ok(out)
    }
    fn step(&mut self) -> Result<()> {
        self.done += 1;
        tick(self.progress, 0.4 + 0.6 * self.done as f64 / self.total as f64)
    }
    fn path(&mut self, p: &usvg::Path, page: Affine) -> Option<Shape> {
        if !p.is_visible() {
            self.b.warn.add("a hidden shape was not imported");
            return None;
        }
        let m = page * affine(p.abs_transform());
        let mut pen = Pen::default();
        let at = |q: usvg::tiny_skia_path::Point| m * Point::new(q.x as f64, q.y as f64);
        for s in p.data().segments() {
            match s {
                PathSegment::MoveTo(a) => pen.move_to(at(a)),
                PathSegment::LineTo(a) => pen.line_to(at(a)),
                PathSegment::QuadTo(a, b) => pen.quad_to(at(a), at(b)),
                PathSegment::CubicTo(a, b, c) => pen.cubic_to(at(a), at(b), at(c)),
                PathSegment::Close => pen.close(),
            }
        }
        let path = crate::arcs::recover(&pen.finish());
        let fill = p.fill().map(|f| (paint(f.paint()), f.rule()));
        let stroke = p.stroke().map(|s| {
            if s.dasharray().is_some() {
                self.b.warn.add("a dashed line was imported as a continuous line");
            }
            if s.width().get() as f64 * m.determinant().abs().sqrt() > 1.0 {
                self.b.warn.add("a line wider than 1 mm was imported as its centre line");
            }
            paint(s.paint())
        });
        if let Some((_, rule)) = fill
            && rule == usvg::FillRule::NonZero
            && crate::build::overlapping_same_direction(&path)
        {
            self.b.warn.add("a shape has overlapping parts that would be filled in the original but become holes; weld it before filling");
        }
        if fill.is_some_and(|f| !f.0.1) || stroke.is_some_and(|s| !s.1) {
            self.b.warn.add("a gradient or pattern was replaced by a single colour");
        }
        self.b.painted(path, fill.map(|f| f.0.0), stroke.map(|s| s.0), p.id())
    }
    fn image(&mut self, i: &usvg::Image, page: Affine) -> Option<Shape> {
        self.images += 1;
        if !i.is_visible() {
            self.b.warn.add("a hidden image was not imported");
            return None;
        }
        let (bytes, ext) = match i.kind() {
            usvg::ImageKind::JPEG(b) => (b, "jpg"),
            usvg::ImageKind::PNG(b) => (b, "png"),
            usvg::ImageKind::GIF(b) => (b, "gif"),
            usvg::ImageKind::WEBP(b) => (b, "webp"),
            usvg::ImageKind::SVG(_) => {
                self.b.warn.add("an SVG nested as an image was not imported");
                return None;
            }
        };
        if let Err(e) = raster::facts(bytes) {
            self.b.warn.add(format!("an embedded image was left out: {e}"));
            return None;
        }
        let name = if i.id().is_empty() { format!("{} image {}", self.stem, self.images) } else { i.id().into() };
        let res = self.b.resource(format!("{name}.{ext}"), None, bytes.to_vec());
        let (w, h) = (i.size().width() as f64, i.size().height() as f64);
        // Unit square with y up to image pixels with y down.
        let m = page * affine(i.abs_transform()) * Affine::new([w, 0.0, 0.0, -h, 0.0, h]);
        let op = self.b.op([0; 3], OpKind::Image, "Image");
        self.b.bitmap(res, m, op, i.id())
    }
}

fn escape(s: &str) -> String {
    let mut o = String::with_capacity(s.len());
    for c in s.chars() {
        match c {
            '&' => o.push_str("&amp;"),
            '<' => o.push_str("&lt;"),
            '>' => o.push_str("&gt;"),
            '"' => o.push_str("&quot;"),
            '\n' | '\r' | '\t' => o.push(' '),
            // Not allowed in XML at all.
            c if c < ' ' || c == '\u{fffe}' || c == '\u{ffff}' => {}
            c => o.push(c),
        }
    }
    o
}
/// Path data in page coordinates (y down, origin at the top left of `page`).
fn path_data(p: &taglio_geometry::PathData, page: Rect) -> String {
    let pt = |q: Point| format!("{} {}", num(q.x - page.x0), num(page.y1 - q.y));
    let mut d = String::new();
    for c in p.contours.iter().filter(|c| c.nodes.len() > 1) {
        if !d.is_empty() {
            d.push(' ');
        }
        let _ = write!(d, "M{}", pt(c.nodes[0].p));
        let n = c.segment_count();
        for (i, (a, s, b)) in c.segments().enumerate() {
            match s {
                Segment::Line if c.closed && i + 1 == n => {}
                Segment::Line => {
                    let _ = write!(d, " L{}", pt(b));
                }
                Segment::Cubic { c1, c2 } => {
                    let _ = write!(d, " C{} {} {}", pt(c1), pt(c2), pt(b));
                }
                Segment::Arc { bulge } => match taglio_geometry::path::arc_params(a, b, bulge) {
                    None => {
                        let _ = write!(d, " L{}", pt(b));
                    }
                    Some((_, r, _, sweep)) => {
                        // At most a third of a turn each, so that the arc flags stay unambiguous.
                        let n = (sweep.abs() / 2.2).ceil().max(1.0) as usize;
                        for k in 1..=n {
                            let e = if k == n { b } else { s.eval(a, b, k as f64 / n as f64) };
                            // Counter-clockwise with y up is sweep flag 0 once y points down.
                            let _ = write!(d, " A{} {} 0 0 {} {}", num(r), num(r), u8::from(sweep < 0.0), pt(e));
                        }
                    }
                },
            }
        }
        if c.closed {
            d.push_str(" Z");
        }
    }
    d
}

struct Writer {
    out: String,
    page: Rect,
    ids: std::collections::BTreeSet<String>,
}
impl Writer {
    /// The shape's name when it is a usable and unique XML identifier.
    fn id(&mut self, s: &Shape) -> String {
        let n = &s.name;
        let ok = n.starts_with(|c: char| c.is_ascii_alphabetic() || c == '_')
            && n.chars().all(|c| c.is_ascii_alphanumeric() || "-_.".contains(c));
        let mut id = if ok { n.clone() } else { format!("s-{}", s.id) };
        let base = id.clone();
        let mut k = 2;
        while !self.ids.insert(id.clone()) {
            id = format!("{base}-{k}");
            k += 1;
        }
        let title = if ok || n.is_empty() { String::new() } else { format!(" data-name=\"{}\"", escape(n)) };
        format!("id=\"{id}\"{title}")
    }
    fn nodes(&mut self, v: &[Node<'_>], depth: usize) {
        let pad = " ".repeat(depth.min(20));
        for n in v {
            match n {
                Node::Group { shape, children } => {
                    let id = self.id(shape);
                    let _ = writeln!(self.out, "{pad}<g {id}>");
                    self.nodes(children, depth + 1);
                    let _ = writeln!(self.out, "{pad}</g>");
                }
                Node::Path(p) => {
                    let id = self.id(p.shape);
                    let [r, g, b] = p.color;
                    let color = format!("#{r:02x}{g:02x}{b:02x}");
                    let paint = |on: bool| if on { color.as_str() } else { "none" };
                    let op = p.op.map(|o| format!(" data-operation=\"{}\"", escape(&o.name))).unwrap_or_default();
                    let d = path_data(&p.path, self.page);
                    let _ = writeln!(self.out, "{pad}<path {id}{op} fill=\"{}\" stroke=\"{}\" d=\"{d}\"/>", paint(p.fill), paint(p.stroke));
                }
                Node::Image(i) => {
                    let id = self.id(i.shape);
                    // Unit square with y down to the page.
                    let c = (Affine::new([1.0, 0.0, 0.0, -1.0, -self.page.x0, self.page.y1])
                        * i.transform
                        * Affine::new([1.0, 0.0, 0.0, -1.0, 0.0, 1.0]))
                    .as_coeffs();
                    let (w, h) = (c[0].hypot(c[1]), c[2].hypot(c[3]));
                    let m = [c[0] / w, c[1] / w, c[2] / h, c[3] / h].map(|v| format!("{v:.9}")).join(" ");
                    let data = base64(&i.image.bytes);
                    let _ = writeln!(
                        self.out,
                        "{pad}<image {id} width=\"{}\" height=\"{}\" preserveAspectRatio=\"none\" transform=\"matrix({m} {} {})\" xlink:href=\"data:{};base64,{data}\"/>",
                        num(w),
                        num(h),
                        num(c[4]),
                        num(c[5]),
                        i.image.mime
                    );
                }
            }
        }
    }
}
fn base64(b: &[u8]) -> String {
    const T: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut o = String::with_capacity(b.len().div_ceil(3) * 4);
    for c in b.chunks(3) {
        let v = (c[0] as u32) << 16 | (*c.get(1).unwrap_or(&0) as u32) << 8 | *c.get(2).unwrap_or(&0) as u32;
        for k in 0..4 {
            o.push(if k <= c.len() { T[(v >> (18 - 6 * k)) as usize & 63] as char } else { '=' });
        }
    }
    o
}
fn export(p: &Project, r: &Resolver<'_>, o: &ExportOptions, progress: &mut Progress<'_>) -> Result<Exported> {
    let mut d = emit::collect(p, r, o, true, progress)?;
    let page = d.page(p);
    let (w, h) = (num(page.width()), num(page.height()));
    let mut out = Writer { out: String::new(), page, ids: Default::default() };
    let _ = writeln!(
        out.out,
        "<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n<svg xmlns=\"http://www.w3.org/2000/svg\" xmlns:xlink=\"http://www.w3.org/1999/xlink\" version=\"1.1\" width=\"{w}mm\" height=\"{h}mm\" viewBox=\"0 0 {w} {h}\">\n<title>{}</title>\n<g fill-rule=\"evenodd\" stroke-width=\"0.1\">",
        escape(&p.name)
    );
    out.nodes(&d.nodes, 1);
    out.out.push_str("</g>\n</svg>\n");
    tick(progress, 0.95)?;
    Ok(Exported { bytes: out.out.into_bytes(), report: d.report("svg") })
}

#[cfg(test)]
mod tests {
    #[test]
    fn base64_padding() {
        assert_eq!(["", "f", "fo", "foo", "foob"].map(|s| super::base64(s.as_bytes())), ["", "Zg==", "Zm8=", "Zm9v", "Zm9vYg=="]);
    }
}
