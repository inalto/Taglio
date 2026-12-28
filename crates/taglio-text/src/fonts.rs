//! Font lookup and text layout.
use crate::shx::{ShxError, ShxFont};
use crate::variables::{self, Part, VariableError};
use crate::{barcode, stroke};
use fontdb::{Database, ID, Source};
use harfrust::{BufferFlags, Direction, Feature, ShapeOptions, ShaperFont, unicode as uni};
use std::collections::BTreeSet;
use std::sync::{Arc, Mutex};
use taglio_document::resolve::{OutlineProvider, VariableContext};
use taglio_document::{BarcodeShape, HAlign, TextShape, VAlign};
use taglio_geometry::boolean::{self, BoolOp};
use taglio_geometry::{Affine, Contour, DEFAULT_TOLERANCE, PathData, Point, Segment, Vec2};
use ttf_parser::{Face, GlyphId, OutlineBuilder, PlatformId, Tag};
use unicode_bidi::BidiInfo;

#[derive(Debug, Clone, PartialEq, thiserror::Error)]
pub enum TextError {
    #[error(transparent)]
    Variable(#[from] VariableError),
    #[error("the text height must be a positive number")]
    Height,
    #[error("'{0}' is not a valid value for a text setting")]
    Setting(&'static str),
    #[error("the bend radius is too small for this text; it must be at least {0:.2} mm")]
    BendRadius(f64),
    #[error("the baseline path is empty")]
    EmptyPath,
    #[error("this is not a font file, or it is damaged")]
    NotAFont,
    #[error("the font '{0}' cannot be read; it may have been removed or damaged")]
    Unreadable(String),
    #[error(transparent)]
    Shx(#[from] ShxError),
    #[error("the letters could not be welded: {0}")]
    Weld(String),
}
type Result<T> = std::result::Result<T, TextError>;

/// Slant used when a family has no italic face.
const SLANT_DEG: f64 = 12.0;
/// Tried in this order when a font is missing, so that results do not depend on the load order.
const PREFERRED: [&str; 7] = ["arial", "helvetica", "liberation sans", "dejavu sans", "noto sans", "segoe ui", "roboto"];

/// A character, or several that belong together, ready to be placed: millimetres, baseline at zero, pen
/// starting at zero.
struct Glyph {
    path: PathData,
    advance: f64,
    /// Joined to its neighbours as in Arabic, so no space may come between them.
    joined: bool,
    /// The font has nothing to draw for this character; `path` is a box.
    missing: bool,
}
trait Glyphs {
    fn glyph(&self, c: char) -> Result<Glyph>;
    /// The glyphs of a text without tabs or line breaks, from left to right. `spaced` text has no ligatures.
    fn line(&self, text: &str, _spaced: bool) -> Result<Vec<Glyph>> {
        text.chars().filter(|c| !ignorable(*c)).map(|c| self.glyph(c)).collect()
    }
    /// Distance between baselines and depth of descenders (negative), in millimetres.
    fn pitch(&self) -> f64;
    fn descender(&self) -> f64;
}

/// Characters that take part in line breaking or shaping but have no picture.
fn ignorable(c: char) -> bool {
    c.is_control()
        || matches!(c, '\u{ad}' | '\u{200b}'..='\u{200f}' | '\u{2028}'..='\u{202e}' | '\u{2060}'..='\u{2069}' | '\u{fe00}'..='\u{fe0f}' | '\u{feff}')
}
/// Stand-in for a missing character: visible in the preview, unlike a gap.
fn missing_box(height: f64) -> Glyph {
    let r = taglio_geometry::Rect::new(height * 0.1, 0.0, height * 0.6, height);
    Glyph { path: PathData::rect(r, 0.0), advance: height * 0.7, joined: false, missing: true }
}

struct StrokeGlyphs {
    height: f64,
}
impl Glyphs for StrokeGlyphs {
    fn glyph(&self, c: char) -> Result<Glyph> {
        let k = self.height / stroke::CAP;
        let c = if c == '\u{a0}' { ' ' } else { c };
        Ok(stroke::glyph(c).map_or_else(
            || missing_box(self.height),
            |(p, a)| Glyph { path: p.transformed(Affine::scale(k)), advance: a * k, joined: false, missing: false },
        ))
    }
    fn pitch(&self) -> f64 {
        stroke::LINE_PITCH / stroke::CAP * self.height
    }
    fn descender(&self) -> f64 {
        stroke::DESCENDER / stroke::CAP * self.height
    }
}
struct ShxGlyphs<'a> {
    font: &'a ShxFont,
    height: f64,
}
impl Glyphs for ShxGlyphs<'_> {
    fn glyph(&self, c: char) -> Result<Glyph> {
        let k = self.height / self.font.above;
        let c = if c == '\u{a0}' { ' ' } else { c };
        let g = self.font.code_for(c).map(|n| self.font.glyph(n)).transpose()?.flatten();
        Ok(g.map_or_else(
            || missing_box(self.height),
            |g| Glyph { path: g.path.transformed(Affine::scale(k)), advance: g.end.x * k, joined: false, missing: false },
        ))
    }
    fn pitch(&self) -> f64 {
        // The line spacing of CAD drawings: five thirds of the capital height.
        self.height * 5.0 / 3.0
    }
    fn descender(&self) -> f64 {
        -self.font.below / self.font.above * self.height
    }
}
struct FaceGlyphs<'a> {
    face: Face<'a>,
    height: f64,
    k: f64,
    shaping: harfrust::Font,
}
#[derive(Default)]
struct Pen {
    out: Vec<Contour>,
    cur: Contour,
}
impl Pen {
    fn seg(&mut self, to: Point, seg: Segment) {
        if let Some(n) = self.cur.nodes.last_mut() {
            n.seg = seg;
        }
        self.cur.push(to, Segment::Line);
    }
    fn finish(&mut self) {
        let mut c = std::mem::take(&mut self.cur);
        // A closed contour returns to its first node; do not repeat it.
        if c.nodes.len() > 1 && c.nodes.first().map(|n| n.p) == c.nodes.last().map(|n| n.p) {
            c.nodes.pop();
        }
        c.closed = true;
        if c.nodes.len() > 1 {
            self.out.push(c);
        }
    }
}
fn pt(x: f32, y: f32) -> Point {
    Point::new(x.into(), y.into())
}
impl OutlineBuilder for Pen {
    fn move_to(&mut self, x: f32, y: f32) {
        self.finish();
        self.cur.push(pt(x, y), Segment::Line);
    }
    fn line_to(&mut self, x: f32, y: f32) {
        self.seg(pt(x, y), Segment::Line);
    }
    fn quad_to(&mut self, x1: f32, y1: f32, x: f32, y: f32) {
        let (a, q, b) = (self.cur.nodes.last().map_or(Point::ZERO, |n| n.p), pt(x1, y1), pt(x, y));
        self.seg(b, Segment::Cubic { c1: a.lerp(q, 2.0 / 3.0), c2: b.lerp(q, 2.0 / 3.0) });
    }
    fn curve_to(&mut self, x1: f32, y1: f32, x2: f32, y2: f32, x: f32, y: f32) {
        self.seg(pt(x, y), Segment::Cubic { c1: pt(x1, y1), c2: pt(x2, y2) });
    }
    fn close(&mut self) {
        self.finish();
    }
}
/// Fonts fill with the non-zero rule, the rest of the application with even-odd. They agree unless
/// contours overlap, as in many variable fonts; those glyphs are united first.
fn even_odd(p: PathData, tol: f64) -> PathData {
    let polys = p.flatten(tol);
    let areas: Vec<f64> = polys.iter().map(|c| c.signed_area()).collect();
    let sign = areas.iter().copied().max_by(|a, b| a.abs().total_cmp(&b.abs())).unwrap_or(0.0).signum();
    let boxes: Vec<_> = polys.iter().map(|c| c.bounds()).collect();
    let crosses = |i: usize, j: usize| {
        let (Some(a), Some(b)) = (boxes[i], boxes[j]) else { return false };
        a.overlaps(b)
            && polys[i].edges().any(|(p, q)| {
                polys[j].edges().any(|(r, s)| {
                    let side = |a: Point, b: Point, c: Point| (b - a).cross(c - a);
                    side(p, q, r) * side(p, q, s) < 0.0 && side(r, s, p) * side(r, s, q) < 0.0
                })
            })
    };
    // Winding number around a contour's first point, from the other contours only.
    let nested = |i: usize| -> f64 {
        (0..polys.len())
            .filter(|j| *j != i && polys[i].pts.first().is_some_and(|q| polys[*j].contains(*q)))
            .map(|j| areas[j].signum() * sign)
            .sum()
    };
    let n = polys.len();
    let clean = n < 2 || (0..n).all(|i| nested(i) == if areas[i] * sign > 0.0 { 0.0 } else { 1.0 } && (i + 1..n).all(|j| !crosses(i, j)));
    if clean {
        return p;
    }
    // Cut every hole out of the smallest outer contour around it, then unite the results.
    let one = |i: usize| PathData { contours: vec![p.contours[i].clone()] };
    let mut parts: Vec<(usize, PathData)> = (0..n).filter(|i| areas[*i] * sign > 0.0).map(|i| (i, one(i))).collect();
    parts.sort_by(|a, b| areas[a.0].abs().total_cmp(&areas[b.0].abs()));
    for h in (0..n).filter(|i| areas[*i] * sign < 0.0) {
        let inside = |o: usize| polys[h].pts.first().is_some_and(|q| polys[o].contains(*q));
        if let Some((_, part)) = parts.iter_mut().find(|(o, _)| areas[*o].abs() > areas[h].abs() && inside(*o))
            && let Ok(cut) = boolean::boolean(part, &one(h), BoolOp::Subtract, tol)
        {
            *part = cut;
        }
    }
    let parts: Vec<PathData> = parts.into_iter().map(|p| p.1).collect();
    boolean::weld(&parts, tol).unwrap_or(p)
}

impl<'a> FaceGlyphs<'a> {
    fn new(data: &'a [u8], index: u32, height: f64, bold: bool, mut shaping: harfrust::Font) -> Option<Self> {
        let mut face = Face::parse(data, index).ok()?;
        if bold {
            // Does nothing unless the font has a weight axis.
            let _ = face.set_variation(Tag::from_bytes(b"wght"), 700.0);
            shaping = shaping.instance_builder().variations([("wght", 700.0)]).build();
        }
        // The measured height is preferred: the metric is wrong or absent in many free fonts.
        let measured = face.glyph_index('H').and_then(|g| face.glyph_bounding_box(g)).map(|b| b.y_max);
        let cap = measured.or(face.capital_height()).filter(|c| *c > 0).map_or(f64::from(face.units_per_em()) * 0.7, f64::from);
        Some(Self { face, height, k: height / cap, shaping })
    }
    /// Outline in millimetres, or `None` if the font draws nothing.
    fn outline(&self, id: u16) -> Option<PathData> {
        let mut pen = Pen::default();
        self.face.outline_glyph(GlyphId(id), &mut pen)?;
        pen.finish();
        let path = even_odd(PathData { contours: pen.out }, 0.001 / self.k);
        (!path.contours.is_empty()).then(|| path.transformed(Affine::scale(self.k)))
    }
    /// Shape a run of one direction and script.
    fn run(&self, font: &ShaperFont, line: &str, r: std::ops::Range<usize>, rtl: bool, features: &[Feature], out: &mut Vec<Glyph>) {
        let mut b = harfrust::Buffer::new();
        b.set_pre_context(&line[..r.start]);
        b.set_post_context(&line[r.end..]);
        let mut flags = BufferFlags::REMOVE_DEFAULT_IGNORABLES;
        flags.set(BufferFlags::BEGINNING_OF_TEXT, r.start == 0);
        flags.set(BufferFlags::END_OF_TEXT, r.end == line.len());
        b.set_flags(flags);
        for (i, c) in line[r.clone()].char_indices().filter(|(_, c)| !c.is_control()) {
            b.push(c as u32, (r.start + i) as u32);
        }
        b.set_direction(if rtl { Direction::RightToLeft } else { Direction::LeftToRight });
        b.guess_segment_properties();
        if harfrust::shape(font, &mut b, ShapeOptions::new().features(features)).is_err() {
            // Only possible with a font this library cannot read at all.
            out.extend(line[r].chars().filter(|c| !ignorable(*c)).map(|_| missing_box(self.height)));
            return;
        }
        let (infos, places) = (b.glyph_infos(), b.glyph_positions());
        let mut starts: Vec<usize> = infos.iter().map(|g| g.cluster as usize).collect();
        starts.sort_unstable();
        starts.dedup();
        let mut i = 0;
        while i < infos.len() {
            // Glyphs of one cluster, such as a letter and its marks, move together.
            let cluster = infos[i].cluster as usize;
            let end = starts.iter().copied().find(|s| *s > cluster).unwrap_or(r.end);
            let text = &line[cluster..end];
            let (mut x, mut y, mut path, mut missing) = (0.0, 0.0, PathData::default(), false);
            while i < infos.len() && infos[i].cluster as usize == cluster {
                let p = &places[i];
                match u16::try_from(infos[i].glyph_id) {
                    Ok(id) if id != 0 => {
                        let at = Vec2::new((x + f64::from(p.x_offset)) * self.k, (y + f64::from(p.y_offset)) * self.k);
                        if let Some(o) = self.outline(id) {
                            path.contours.extend(o.transformed(Affine::translate(at)).contours);
                        }
                    }
                    _ => missing = true,
                }
                x += f64::from(p.x_advance);
                y += f64::from(p.y_advance);
                i += 1;
            }
            let visible = text.chars().any(|c| !c.is_whitespace() && !ignorable(c));
            // Colour and bitmap fonts have glyphs without outlines.
            if visible && (missing || path.contours.is_empty()) {
                out.push(missing_box(self.height));
            } else {
                let joined = text.chars().any(is_joining);
                out.push(Glyph { path, advance: x * self.k, joined, missing: false });
            }
        }
    }
}
/// Letters of scripts whose letters are connected in a word.
fn is_joining(c: char) -> bool {
    matches!(&uni::script(c as u32).tag().to_be_bytes(), b"Arab" | b"Syrc" | b"Mong" | b"Nkoo" | b"Adlm" | b"Rohg" | b"Mand" | b"Phag")
        || matches!(&uni::script(c as u32).tag().to_be_bytes(), b"Deva" | b"Beng" | b"Guru")
}
/// Split where the script changes; signs and marks belong to the letters before them.
fn by_script(text: &str, r: std::ops::Range<usize>) -> Vec<std::ops::Range<usize>> {
    let mut out: Vec<std::ops::Range<usize>> = vec![];
    let mut last = None;
    for (i, c) in text[r.clone()].char_indices() {
        let at = r.start + i;
        let tag = uni::script(c as u32).tag().to_be_bytes();
        let own = (!matches!(&tag, b"Zyyy" | b"Zinh" | b"Zzzz")).then_some(tag);
        if out.is_empty() || own.is_some() && last.is_some() && own != last {
            out.push(at..at);
        }
        last = own.or(last);
        if let Some(o) = out.last_mut() {
            o.end = at + c.len_utf8();
        }
    }
    out
}
impl Glyphs for FaceGlyphs<'_> {
    fn glyph(&self, c: char) -> Result<Glyph> {
        let Some(id) = self.face.glyph_index(c).filter(|g| g.0 != 0) else { return Ok(missing_box(self.height)) };
        let advance = f64::from(self.face.glyph_hor_advance(id).unwrap_or(0)) * self.k;
        match self.outline(id.0) {
            Some(path) => Ok(Glyph { path, advance, joined: false, missing: false }),
            None if c.is_whitespace() => Ok(Glyph { path: PathData::default(), advance, joined: false, missing: false }),
            None => Ok(missing_box(self.height)),
        }
    }
    fn line(&self, text: &str, spaced: bool) -> Result<Vec<Glyph>> {
        let font = ShaperFont::new(&self.shaping);
        let off = |t: &[u8; 4]| Feature::new(harfrust::Tag::new(t), 0, ..);
        let features = if spaced { vec![off(b"liga"), off(b"clig")] } else { vec![] };
        let mut out = vec![];
        let bidi = BidiInfo::new(text, None);
        for p in &bidi.paragraphs {
            let (levels, runs) = bidi.visual_runs(p, p.range.clone());
            for r in runs {
                let rtl = levels[r.start].is_rtl();
                let mut parts = by_script(text, r);
                if rtl {
                    parts.reverse();
                }
                for part in parts {
                    self.run(&font, text, part, rtl, &features, &mut out);
                }
            }
        }
        Ok(out)
    }
    fn pitch(&self) -> f64 {
        let f = &self.face;
        let p = f64::from(f.ascender()) - f64::from(f.descender()) + f64::from(f.line_gap());
        if p > 0.0 { p * self.k } else { self.height * 5.0 / 3.0 }
    }
    fn descender(&self) -> f64 {
        f64::from(self.face.descender()).min(0.0) * self.k
    }
}

enum Font<'a> {
    Stroke,
    Shx(&'a ShxFont),
    Face(ID),
}
struct Choice<'a> {
    font: Font<'a>,
    slant: bool,
    notes: Vec<String>,
}
/// Fonts available to the application and the layout of text with them.
pub struct TextEngine {
    db: Database,
    /// Faces added at run time win over system fonts of the same name.
    added: Vec<ID>,
    /// Sorted by lower-case file name without extension.
    shx: Vec<(String, String, ShxFont)>,
    /// Fonts used last, prepared for shaping.
    shaping: Mutex<Vec<(ID, harfrust::Font)>>,
}
impl Default for TextEngine {
    fn default() -> Self {
        Self::empty()
    }
}
fn shx_key(name: &str) -> String {
    let n = name.trim().to_lowercase();
    n.strip_suffix(".shx").map(str::to_string).unwrap_or(n)
}
impl TextEngine {
    /// Only the built-in engraving font.
    pub fn empty() -> Self {
        Self { db: Database::new(), added: vec![], shx: vec![], shaping: Mutex::default() }
    }
    /// The fonts installed on this computer. Takes a moment, so keep the result.
    pub fn system() -> Self {
        let mut e = Self::empty();
        e.db.load_system_fonts();
        e
    }
    /// Add a TrueType or OpenType font or collection; returns the family names it contains.
    pub fn add_font_bytes(&mut self, bytes: Vec<u8>) -> Result<Vec<String>> {
        let ids = self.db.load_font_source(Source::Binary(Arc::new(bytes)));
        if ids.is_empty() {
            return Err(TextError::NotAFont);
        }
        let mut names: Vec<String> = ids.iter().filter_map(|i| self.db.face(*i)?.families.first().map(|f| f.0.clone())).collect();
        names.sort();
        names.dedup();
        self.added.extend(ids);
        Ok(names)
    }
    /// Add an SHX font under its file name.
    pub fn add_shx(&mut self, file_name: &str, bytes: &[u8]) -> Result<()> {
        let font = ShxFont::parse(bytes)?;
        let key = shx_key(file_name);
        self.shx.retain(|f| f.0 != key);
        self.shx.push((key, file_name.trim().to_string(), font));
        self.shx.sort_by(|a, b| a.0.cmp(&b.0));
        Ok(())
    }
    /// Names that can be used as [`TextShape::font`], the built-in font first.
    pub fn families(&self) -> Vec<String> {
        let mut v: Vec<String> =
            self.db.faces().filter_map(|f| f.families.first().map(|n| n.0.clone())).chain(self.shx.iter().map(|f| f.1.clone())).collect();
        v.sort_by_cached_key(|n| (n.to_lowercase(), n.clone()));
        v.dedup();
        v.retain(|n| n != stroke::FAMILY);
        v.insert(0, stroke::FAMILY.into());
        v
    }
    /// Best face of a family, and whether it has the requested weight and slant.
    fn face(&self, family: &str, t: &TextShape) -> Option<(ID, bool, bool)> {
        let want = if t.bold { 700i32 } else { 400 };
        let italic = |f: &fontdb::FaceInfo| f.style != fontdb::Style::Normal;
        let best = self.db.faces().filter(|f| f.families.iter().any(|n| n.0.to_lowercase() == family)).min_by_key(|f| {
            let added = self.added.iter().rposition(|i| *i == f.id).map_or(0, |i| i + 1);
            let stretch = (i32::from(f.stretch.to_number()) - i32::from(fontdb::Stretch::Normal.to_number())).abs();
            (
                std::cmp::Reverse(added > 0),
                italic(f) != t.italic,
                stretch,
                (i32::from(f.weight.0) - want).abs(),
                std::cmp::Reverse(added),
                f.post_script_name.clone(),
            )
        })?;
        let has_axis = || {
            let axis =
                |d: &[u8], i| Face::parse(d, i).is_ok_and(|f| f.variation_axes().into_iter().any(|a| a.tag == Tag::from_bytes(b"wght")));
            self.db.with_face_data(best.id, axis).unwrap_or(false)
        };
        Some((best.id, !t.bold || best.weight.0 >= 600 || has_axis(), italic(best) == t.italic))
    }
    fn choose(&self, t: &TextShape) -> Choice<'_> {
        let mut notes = vec![];
        let wanted = t.font.trim();
        let no_bold = |notes: &mut Vec<String>, name: &str| {
            if t.bold {
                notes.push(format!("'{name}' has no bold style; the regular weight is used"));
            }
        };
        if wanted.eq_ignore_ascii_case(stroke::FAMILY) {
            no_bold(&mut notes, stroke::FAMILY);
            return Choice { font: Font::Stroke, slant: t.italic, notes };
        }
        let as_face = |family: &str, notes: &mut Vec<String>| {
            let (id, weight_ok, style_ok) = self.face(&family.to_lowercase(), t)?;
            if !weight_ok {
                no_bold(notes, family);
            }
            // An upright request answered by an italic-only family stays italic.
            Some((Font::Face(id), t.italic && !style_ok))
        };
        if !wanted.is_empty() {
            let key = shx_key(wanted);
            let shx = self.shx.iter().find(|f| f.0 == key);
            // A family may share its name with an SHX file, so the extension decides.
            let face = if wanted.to_lowercase().ends_with(".shx") { None } else { as_face(wanted, &mut notes) };
            if let Some((font, slant)) = face {
                return Choice { font, slant, notes };
            }
            if let Some(f) = shx {
                no_bold(&mut notes, &f.1);
                return Choice { font: Font::Shx(&f.2), slant: t.italic, notes };
            }
        }
        // Families that can write Latin text; symbol fonts are useless as a substitute.
        let known: BTreeSet<String> = self.db.faces().filter_map(|f| f.families.first().map(|n| n.0.to_lowercase())).collect();
        let latin = |f: &str| {
            self.face(f, t)
                .is_some_and(|(id, ..)| self.db.with_face_data(id, |d, i| Face::parse(d, i).is_ok_and(|f| is_latin(&f))).unwrap_or(false))
        };
        let pick = PREFERRED.iter().map(|s| s.to_string()).filter(|p| known.contains(p)).chain(known.iter().cloned()).find(|f| latin(f));
        let (font, slant, name) = match pick.and_then(|f| as_face(&f, &mut notes)) {
            Some((Font::Face(id), slant)) => {
                let name = self.db.face(id).and_then(|f| f.families.first()).map_or_else(String::new, |n| n.0.clone());
                (Font::Face(id), slant, name)
            }
            _ => {
                no_bold(&mut notes, stroke::FAMILY);
                (Font::Stroke, t.italic, stroke::FAMILY.to_string())
            }
        };
        let why = if wanted.is_empty() { "No font is selected".to_string() } else { format!("Font '{wanted}' is not installed") };
        notes.insert(0, format!("{why}; '{name}' is used instead"));
        Choice { font, slant, notes }
    }
    fn shaping(&self, id: ID, data: &[u8], index: u32) -> Option<harfrust::Font> {
        const KEPT: usize = 8;
        let mut v = self.shaping.lock().unwrap_or_else(|e| e.into_inner());
        let f = match v.iter().position(|f| f.0 == id) {
            Some(i) => v.remove(i).1,
            None => harfrust::Font::new(data.to_vec(), index)?,
        };
        v.push((id, f.clone()));
        if v.len() > KEPT {
            v.remove(0);
        }
        Some(f)
    }
    fn with<T>(&self, t: &TextShape, font: &Font, f: impl FnOnce(&dyn Glyphs) -> Result<T>) -> Result<T> {
        match font {
            Font::Stroke => f(&StrokeGlyphs { height: t.height }),
            Font::Shx(font) => f(&ShxGlyphs { font, height: t.height }),
            Font::Face(id) => {
                let bad = || {
                    TextError::Unreadable(if t.font.is_empty() {
                        self.db.face(*id).map_or_else(String::new, |f| f.post_script_name.clone())
                    } else {
                        t.font.clone()
                    })
                };
                self.db
                    .with_face_data(*id, |data, index| {
                        let shaping = self.shaping(*id, data, index).ok_or_else(bad)?;
                        f(&FaceGlyphs::new(data, index, t.height, t.bold, shaping).ok_or_else(bad)?)
                    })
                    .ok_or_else(bad)?
            }
        }
    }
    /// Outline of a text whose variables have already been resolved.
    pub fn layout(&self, t: &TextShape, text: &str) -> Result<PathData> {
        if !(t.height > 0.0 && t.height.is_finite()) {
            return Err(TextError::Height);
        }
        for (v, name) in [
            (t.letter_spacing, "letter spacing"),
            (t.line_spacing, "line spacing"),
            (t.bend_radius, "bend radius"),
            (t.fit_width.unwrap_or(1.0), "fit width"),
        ] {
            if !v.is_finite() {
                return Err(TextError::Setting(name));
            }
        }
        if t.fit_width.is_some_and(|w| w <= 0.0) {
            return Err(TextError::Setting("fit width"));
        }
        let c = self.choose(t);
        self.with(t, &c.font, |g| arrange(t, text, g, c.slant))
    }
    /// Problems with a text shape that do not prevent it from being drawn, or that will.
    /// Characters coming from variables are only checked for digits; see [`Self::diagnose_resolved`].
    pub fn diagnose(&self, t: &TextShape) -> Vec<String> {
        match variables::parse(&t.text) {
            Ok(parts) => {
                let text: String = parts.iter().map(|p| if let Part::Lit(s) = p { s } else { "0123456789" }).collect();
                let mut m = self.messages(t, &text);
                // The real width of a variable is unknown, so only fixed text is laid out.
                if parts.iter().all(|p| matches!(p, Part::Lit(_)))
                    && let Err(e) = self.layout(t, &text)
                {
                    m.push(e.to_string());
                }
                m
            }
            Err(e) => vec![e.to_string()],
        }
    }
    /// Like [`Self::diagnose`], with the variables of one instance filled in.
    pub fn diagnose_resolved(&self, t: &TextShape, ctx: &VariableContext) -> Vec<String> {
        match variables::resolve(&t.text, ctx, t.variable_offset) {
            Ok(text) => {
                let mut m = self.messages(t, &text);
                m.extend(self.layout(t, &text).err().map(|e| e.to_string()));
                m
            }
            Err(e) => vec![e.to_string()],
        }
    }
    fn messages(&self, t: &TextShape, text: &str) -> Vec<String> {
        let c = self.choose(t);
        let mut m = c.notes;
        let text = if t.upper_case { text.to_uppercase() } else { text.to_string() };
        let chars: BTreeSet<char> = text.chars().filter(|c| !ignorable(*c)).collect();
        let missing = self.with(&TextShape { height: 10.0, ..t.clone() }, &c.font, |g| {
            chars.iter().filter_map(|c| g.glyph(*c).map(|g| g.missing.then_some(*c)).transpose()).collect::<Result<Vec<char>>>()
        });
        match missing {
            Ok(v) if v.is_empty() => {}
            Ok(v) => {
                let list: Vec<String> = v.iter().take(10).map(|c| format!("'{c}' (U+{:04X})", *c as u32)).collect();
                let more = if v.len() > 10 { format!(" and {} more", v.len() - 10) } else { String::new() };
                m.push(format!("The font has no outline for {}{more}; a box is drawn instead", list.join(", ")));
            }
            Err(e) => m.push(e.to_string()),
        }
        if !matches!(c.font, Font::Face(_)) && chars.iter().any(
            |c| matches!(*c as u32, 0x590..=0x8FF | 0x900..=0xDFF | 0xE80..=0x109F | 0x1780..=0x17FF | 0xFB1D..=0xFDFF | 0xFE70..=0xFEFE),
        ) {
            m.push("This script needs right-to-left order or joined letters, which need a TrueType or OpenType font; choose one that contains the script".into());
        }
        if t.weld && !matches!(c.font, Font::Face(_)) {
            m.push("Weld has no effect on single-line fonts".into());
        }
        if let Some(p) = &t.on_path {
            if t.bend_radius != 0.0 {
                m.push("The bend radius is ignored because the text follows a path".into());
            }
            if p.contours.len() > 1 {
                m.push("The baseline path has several contours; only the first one is used".into());
            }
            if let (Some(g), Ok(flat)) =
                (p.contours.first(), self.layout(&TextShape { on_path: None, bend_radius: 0.0, ..t.clone() }, &text))
                && flat.bounds().is_some_and(|b| b.width() > g.length() + 1e-6)
            {
                m.push("The text is longer than its baseline path".into());
            }
        }
        m
    }
}
fn is_latin(f: &Face) -> bool {
    // Symbol fonts map letters to pictures.
    let symbol =
        f.tables().cmap.is_some_and(|c| c.subtables.into_iter().any(|s| s.platform_id == PlatformId::Windows && s.encoding_id == 0));
    let drawn = |c: char| f.glyph_index(c).and_then(|g| f.glyph_bounding_box(g)).is_some();
    !symbol && ['H', 'g', '0'].into_iter().all(drawn)
}

fn arrange(t: &TextShape, text: &str, font: &dyn Glyphs, slant: bool) -> Result<PathData> {
    struct Placed {
        x: f64,
        y: f64,
        advance: f64,
        path: PathData,
    }
    let text = text.replace("\r\n", "\n").replace('\r', "\n");
    let text = if t.upper_case { text.to_uppercase() } else { text };
    let gap = t.letter_spacing / 100.0 * t.height;
    let pitch = font.pitch() + t.line_spacing / 100.0 * t.height;
    let skew = Affine::new([1.0, 0.0, SLANT_DEG.to_radians().tan(), 1.0, 0.0, 0.0]);
    let count = text.split('\n').count();
    let last = -pitch * (count - 1) as f64;
    // Vertical anchors: capitals of the first line, descenders of the last one, or the middle
    // between the capitals and the last baseline.
    let up = match t.v_align {
        VAlign::Baseline => 0.0,
        VAlign::Bottom => -(last + font.descender()),
        VAlign::Middle => -(t.height + last) / 2.0,
        VAlign::Top => -t.height,
    };
    let mut all: Vec<Placed> = vec![];
    for (i, line) in text.split('\n').enumerate() {
        let (mut x, from) = (0.0, all.len());
        let y = up - pitch * i as f64;
        // Parts between tabs follow the direction of the whole line.
        let mut parts: Vec<&str> = line.split('\t').collect();
        if parts.len() > 1 && BidiInfo::new(line, None).paragraphs.first().is_some_and(|p| p.level.is_rtl()) {
            parts.reverse();
        }
        for (n, part) in parts.into_iter().enumerate() {
            if n > 0 {
                x += 4.0 * font.glyph(' ')?.advance;
            }
            let mut prev: Option<bool> = None;
            for mut g in font.line(part, gap != 0.0)? {
                if let Some(joined) = prev
                    && !(joined && g.joined)
                {
                    x += gap;
                }
                if slant {
                    g.path.transform(skew);
                }
                all.push(Placed { x, y, advance: g.advance, path: g.path });
                x += g.advance;
                prev = Some(g.joined);
            }
        }
        let shift = match t.h_align {
            HAlign::Left => 0.0,
            HAlign::Center => -x / 2.0,
            HAlign::Right => -x,
        };
        all[from..].iter_mut().for_each(|p| p.x += shift);
    }
    all.retain(|p| !p.path.contours.is_empty());
    let extent = |all: &[Placed]| {
        let b = all.iter().filter_map(|p| p.path.bounds().map(|b| (b.x0 + p.x, b.x1 + p.x)));
        b.reduce(|a, b| (a.0.min(b.0), a.1.max(b.1)))
    };
    if let (Some(fit), Some((x0, x1))) = (t.fit_width, extent(&all))
        && x1 - x0 > fit
    {
        let k = fit / (x1 - x0);
        for p in &mut all {
            p.path.transform(Affine::scale_non_uniform(k, 1.0));
            p.x *= k;
            p.advance *= k;
        }
    }
    // Every letter is moved rigidly: the middle of its advance goes to a point of the baseline.
    let place = |p: &Placed, at: Point, angle: f64| {
        Affine::translate(at.to_vec2()) * Affine::rotate(angle) * Affine::translate((-p.advance / 2.0, p.y))
    };
    let moves: Vec<Affine> = if let Some(guide) = &t.on_path {
        let g = guide.contours.first().map(|c| c.flatten(0.001)).ok_or(TextError::EmptyPath)?;
        let len = g.length();
        if !(len > 1e-9 && len.is_finite()) {
            return Err(TextError::EmptyPath);
        }
        let anchor = match t.h_align {
            HAlign::Left => 0.0,
            HAlign::Center => len / 2.0,
            HAlign::Right => len,
        };
        let mut v = vec![];
        for p in &all {
            let s = anchor + p.x + p.advance / 2.0;
            let s = if g.closed { s.rem_euclid(len) } else { s };
            let (q, d) = g.at_length(s).ok_or(TextError::EmptyPath)?;
            // Beyond the ends of an open path the text goes straight on.
            v.push(place(p, q + d * (s - s.clamp(0.0, len)), d.atan2()));
        }
        v
    } else if t.bend_radius != 0.0
        && let Some((x0, x1)) = extent(&all)
    {
        // Signed radius: positive puts the centre below, so the text rises in the middle.
        let (r, mid) = (t.bend_radius, (x0 + x1) / 2.0);
        let inner =
            all.iter().filter_map(|p| p.path.bounds().map(|b| if r > 0.0 { -(p.y + b.y0) } else { p.y + b.y1 })).fold(0.0, f64::max);
        let least = inner.max((x1 - x0) / std::f64::consts::TAU);
        if r.abs() <= least {
            return Err(TextError::BendRadius(least));
        }
        let turn = |p: &Placed| (p.x + p.advance / 2.0 - mid) / r;
        all.iter().map(|p| (p, turn(p))).map(|(p, a)| place(p, Point::new(mid, -r) + Vec2::new(a.sin(), a.cos()) * r, -a)).collect()
    } else {
        all.iter().map(|p| Affine::translate((p.x, p.y))).collect()
    };
    let parts: Vec<PathData> = all.iter().zip(moves).map(|(p, m)| p.path.transformed(m)).collect();
    if t.weld && !parts.is_empty() && parts.iter().all(|p| p.open_count() == 0) {
        return boolean::weld(&parts, DEFAULT_TOLERANCE.min(t.height / 1000.0)).map_err(|e| TextError::Weld(e.to_string()));
    }
    Ok(PathData { contours: parts.into_iter().flat_map(|p| p.contours).collect() })
}

impl OutlineProvider for TextEngine {
    fn text(&self, t: &TextShape, ctx: &VariableContext) -> std::result::Result<PathData, String> {
        let text = variables::resolve(&t.text, ctx, t.variable_offset).map_err(|e| e.to_string())?;
        self.layout(t, &text).map_err(|e| e.to_string())
    }
    fn barcode(&self, b: &BarcodeShape, ctx: &VariableContext) -> std::result::Result<PathData, String> {
        barcode::outline(b, ctx).map_err(|e| e.to_string())
    }
}

#[cfg(test)]
mod tests;
