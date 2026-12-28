//! One-page PDF 1.4 with vector paths and images. No dates or random identifiers: equal designs
//! give equal files.
use super::PT_MM;
use super::images::jpeg_components;
use crate::emit::{self, ImageItem, Node, num};
use crate::*;
use flate2::{Compression, write::ZlibEncoder};
use std::fmt::Write as _;
use std::io::Write as _;
use taglio_geometry::{PathData, Point, Segment};

/// Largest page side in points that PDF 1.4 readers accept without `UserUnit`.
const MAX_SIDE: f64 = 14_400.0;

#[derive(Default)]
struct File {
    out: Vec<u8>,
    offsets: Vec<usize>,
}
impl File {
    /// Object numbers follow the order of the calls, starting at 1.
    fn object(&mut self, body: &str, stream: Option<&[u8]>) {
        self.offsets.push(self.out.len());
        let n = self.offsets.len();
        self.out.extend(format!("{n} 0 obj\n{body}\n").as_bytes());
        if let Some(s) = stream {
            self.out.extend(b"stream\n");
            self.out.extend(s);
            self.out.extend(b"\nendstream\n");
        }
        self.out.extend(b"endobj\n");
    }
}
fn deflate(b: &[u8]) -> Result<Vec<u8>> {
    let mut z = ZlibEncoder::new(vec![], Compression::default());
    z.write_all(b).and_then(|_| z.finish()).map_err(|e| IoError::Invalid(format!("compression failed: {e}")))
}
/// PDF text string in UTF-16, which holds any title.
fn text(s: &str) -> String {
    let hex: String = s.encode_utf16().map(|u| format!("{u:04X}")).collect();
    format!("<FEFF{hex}>")
}
fn outline(s: &mut String, p: &PathData) {
    let pt = |p: Point| format!("{} {}", num(p.x), num(p.y));
    for c in p.contours.iter().filter(|c| c.nodes.len() > 1) {
        let _ = writeln!(s, "{} m", pt(c.nodes[0].p));
        let n = c.segment_count();
        for (i, (a, seg, b)) in c.segments().enumerate() {
            match seg {
                Segment::Line if c.closed && i + 1 == n => {}
                Segment::Line => {
                    let _ = writeln!(s, "{} l", pt(b));
                }
                _ => {
                    for (c1, c2, e) in seg.to_cubics(a, b) {
                        let _ = writeln!(s, "{} {} {} c", pt(c1), pt(c2), pt(e));
                    }
                }
            }
        }
        if c.closed {
            s.push_str("h\n");
        }
    }
}
/// Write an image; returns its object number.
fn image(f: &mut File, i: &ImageItem<'_>) -> Result<usize> {
    let fail = |e: String| IoError::Invalid(format!("the image '{}' cannot be written: {e}", i.shape.label()));
    let info = raster::facts(&i.image.bytes).map_err(fail)?;
    let head = |space: &str, filter: &str, w: u32, h: u32, len: usize, more: &str| {
        format!(
            "<< /Type /XObject /Subtype /Image /Width {w} /Height {h} /ColorSpace /{space} /BitsPerComponent 8 /Filter /{filter} /Length {len}{more} >>"
        )
    };
    if i.image.mime == "image/jpeg" {
        let space = match jpeg_components(&i.image.bytes) {
            Some(1) => Some("DeviceGray"),
            Some(3) => Some("DeviceRGB"),
            _ => None,
        };
        if let Some(space) = space {
            f.object(&head(space, "DCTDecode", info.width, info.height, i.image.bytes.len(), ""), Some(&i.image.bytes));
            return Ok(f.offsets.len());
        }
    }
    let px = raster::decode_raw(&i.image.bytes).map_err(fail)?.to_rgba8();
    let (w, h) = px.dimensions();
    let mut mask = String::new();
    if px.pixels().any(|p| p[3] != 255) {
        let a = deflate(&px.pixels().map(|p| p[3]).collect::<Vec<u8>>())?;
        f.object(&head("DeviceGray", "FlateDecode", w, h, a.len(), ""), Some(&a));
        mask = format!(" /SMask {} 0 R", f.offsets.len());
    }
    let gray = px.pixels().all(|p| p[0] == p[1] && p[1] == p[2]);
    let data: Vec<u8> = if gray { px.pixels().map(|p| p[0]).collect() } else { px.pixels().flat_map(|p| [p[0], p[1], p[2]]).collect() };
    let data = deflate(&data)?;
    f.object(&head(if gray { "DeviceGray" } else { "DeviceRGB" }, "FlateDecode", w, h, data.len(), &mask), Some(&data));
    Ok(f.offsets.len())
}

pub(super) fn export(p: &Project, r: &Resolver<'_>, o: &ExportOptions, format: &str, progress: &mut Progress<'_>) -> Result<Exported> {
    let mut d = emit::collect(p, r, o, true, progress)?;
    let page = d.page(p);
    let (w, h) = (page.width() / PT_MM, page.height() / PT_MM);
    let unit = (w.max(h) / MAX_SIDE).ceil().max(1.0);
    let k = 1.0 / PT_MM / unit;
    let mut f = File { out: b"%PDF-1.4\n%\xE2\xE3\xCF\xD3\n".to_vec(), offsets: vec![] };
    // Images come first so that their numbers are known to the page.
    let mut s = String::new();
    let mut names = String::new();
    let _ = writeln!(s, "{k:.12} 0 0 {k:.12} {} {} cm\n0.1 w 1 j 1 J", num(-page.x0 * k), num(-page.y0 * k));
    let leaves = d.leaves();
    let total = leaves.len();
    for (n, node) in leaves.into_iter().enumerate() {
        tick(progress, 0.6 + 0.35 * n as f64 / total as f64)?;
        match node {
            Node::Path(i) => {
                let [r, g, b] = i.color.map(|c| num(c as f64 / 255.0));
                if i.fill {
                    let _ = writeln!(s, "{r} {g} {b} rg");
                }
                if i.stroke {
                    let _ = writeln!(s, "{r} {g} {b} RG");
                }
                outline(&mut s, &i.path);
                s.push_str(match (i.fill, i.stroke) {
                    (true, true) => "B*\n",
                    (true, false) => "f*\n",
                    _ => "S\n",
                });
            }
            Node::Image(i) => {
                let id = image(&mut f, i)?;
                let _ = write!(names, "/I{id} {id} 0 R ");
                let m = i.transform.as_coeffs().map(|v| format!("{v:.9}")).join(" ");
                let _ = writeln!(s, "q {m} cm /I{id} Do Q");
            }
            Node::Group { .. } => {}
        }
    }
    let content = deflate(s.as_bytes())?;
    f.object(&format!("<< /Length {} /Filter /FlateDecode >>", content.len()), Some(&content));
    let n = f.offsets.len();
    let (pages, page_id, catalog, info) = (n + 1, n + 2, n + 3, n + 4);
    f.object(&format!("<< /Type /Pages /Kids [{page_id} 0 R] /Count 1 >>"), None);
    let user = if unit > 1.0 { format!(" /UserUnit {unit}") } else { String::new() };
    f.object(
        &format!(
            "<< /Type /Page /Parent {pages} 0 R /MediaBox [0 0 {} {}]{user} /Contents {n} 0 R /Resources << /XObject << {names}>> >> >>",
            num(w / unit),
            num(h / unit)
        ),
        None,
    );
    f.object(&format!("<< /Type /Catalog /Pages {pages} 0 R >>"), None);
    f.object(&format!("<< /Title {} /Producer (Taglio {}) >>", text(&p.name), env!("CARGO_PKG_VERSION")), None);
    let xref = f.out.len();
    let size = f.offsets.len() + 1;
    let mut t = format!("xref\n0 {size}\n0000000000 65535 f \n");
    for o in &f.offsets {
        let _ = writeln!(t, "{o:010} 00000 n ");
    }
    let _ = write!(t, "trailer\n<< /Size {size} /Root {catalog} 0 R /Info {info} 0 R >>\nstartxref\n{xref}\n%%EOF\n");
    f.out.extend(t.as_bytes());
    if d.counts.contains_key("groups") {
        d.warn.add("groups were dissolved");
    }
    if format == "ai" {
        d.warn.add("the file is a PDF with the extension .ai: Illustrator opens it, but it holds no Illustrator layers or live effects");
    }
    Ok(Exported { bytes: f.out, report: d.report(format) })
}
