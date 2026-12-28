//! Reader for compiled AutoCAD shape fonts (`.shx`), written from the publicly documented shape
//! description language. Every read is bounds-checked: a damaged file is an error, never a panic.
use std::collections::BTreeMap;
use taglio_geometry::{Contour, PathData, Point, Segment, Vec2};

#[derive(Debug, Clone, PartialEq, thiserror::Error)]
pub enum ShxError {
    #[error("this is not a compiled AutoCAD shape file")]
    NotShx,
    #[error("SHX big fonts (Asian character sets) are not supported; use a TrueType font instead")]
    BigFont,
    #[error("unsupported SHX version '{0}'")]
    Version(String),
    #[error("the SHX file is damaged: it ends inside {0}")]
    Truncated(&'static str),
    #[error("this SHX file holds symbols, not a text font")]
    NotAFont,
    #[error("SHX shape {shape}: {reason}")]
    BadShape { shape: u16, reason: String },
}
type Result<T> = std::result::Result<T, ShxError>;

/// Deepest nesting of subshapes.
const MAX_DEPTH: usize = 16;
/// Most instructions in one glyph, subshapes included.
const MAX_STEPS: usize = 50_000;
const MAX_STACK: usize = 64;

#[derive(Debug, Clone, PartialEq)]
pub struct ShxFont {
    pub name: String,
    /// Height of capitals above the baseline and depth of descenders below it, in font units.
    pub above: f64,
    pub below: f64,
    unicode: bool,
    shapes: BTreeMap<u16, Vec<u8>>,
}
#[derive(Debug, Clone, PartialEq, Default)]
pub struct ShxGlyph {
    /// Open strokes in font units.
    pub path: PathData,
    /// Pen position at the end, where the next character starts.
    pub end: Vec2,
}

struct Reader<'a>(&'a [u8]);
impl<'a> Reader<'a> {
    fn take(&mut self, n: usize, what: &'static str) -> Result<&'a [u8]> {
        let (a, b) = self.0.split_at_checked(n).ok_or(ShxError::Truncated(what))?;
        self.0 = b;
        Ok(a)
    }
    fn u16(&mut self, what: &'static str) -> Result<u16> {
        let b = self.take(2, what)?;
        Ok(u16::from_le_bytes([b[0], b[1]]))
    }
}
/// Split a record into its zero-terminated name and the bytes after it.
fn named(b: &[u8]) -> Option<(String, &[u8])> {
    let n = b.iter().position(|c| *c == 0)?;
    Some((b[..n].iter().map(|c| char::from(*c)).collect(), &b[n + 1..]))
}

impl ShxFont {
    pub fn parse(data: &[u8]) -> Result<Self> {
        let head = data.strip_prefix(b"AutoCAD-86 ").ok_or(ShxError::NotShx)?;
        let end = head.iter().take(40).position(|b| *b == 0x1A).ok_or(ShxError::Truncated("the header"))?;
        let version = String::from_utf8_lossy(&head[..end]).trim().to_ascii_lowercase();
        let mut r = Reader(&head[end + 1..]);
        match version.as_str() {
            "shapes v1.0" | "shapes 1.0" | "shapes v1.1" | "shapes 1.1" => Self::shapes(&mut r),
            "unifont v1.0" | "unifont 1.0" => Self::unifont(&mut r),
            v if v.starts_with("bigfont") => Err(ShxError::BigFont),
            _ => Err(ShxError::Version(version)),
        }
    }
    fn info(rec: &[u8], unicode: bool) -> Result<Self> {
        let (name, rest) = named(rec).ok_or(ShxError::Truncated("the font description"))?;
        let &[above, below, ..] = rest else { return Err(ShxError::Truncated("the font description")) };
        if above == 0 {
            return Err(ShxError::BadShape { shape: 0, reason: "the capital height is zero".into() });
        }
        Ok(Self { name, above: above.into(), below: below.into(), unicode, shapes: BTreeMap::new() })
    }
    fn shapes(r: &mut Reader) -> Result<Self> {
        let (_first, _last, count) = (r.u16("the index")?, r.u16("the index")?, r.u16("the index")?);
        let index = (0..count).map(|_| Ok((r.u16("the index")?, r.u16("the index")?))).collect::<Result<Vec<_>>>()?;
        let mut all = BTreeMap::new();
        for (code, len) in index {
            all.insert(code, r.take(len.into(), "the shape data")?);
        }
        let mut font = Self::info(all.remove(&0).ok_or(ShxError::NotAFont)?, false)?;
        for (code, rec) in all {
            font.add(code, rec)?;
        }
        Ok(font)
    }
    fn unifont(r: &mut Reader) -> Result<Self> {
        let count = r.u16("the index")?;
        let len = r.u16("the font description")?;
        let mut font = Self::info(r.take(len.into(), "the font description")?, true)?;
        // Files differ in whether the count includes the description, so the end marker decides.
        let at_end = |r: &Reader| r.0.is_empty() || (r.0.starts_with(b"EOF") && r.0.len() <= 5);
        let mut found = 0;
        while found < count && !at_end(r) {
            let (code, len) = (r.u16("the shape data")?, r.u16("the shape data")?);
            font.add(code, r.take(len.into(), "the shape data")?)?;
            found += 1;
        }
        if found + 1 < count {
            return Err(ShxError::Truncated("the shape data"));
        }
        Ok(font)
    }
    fn add(&mut self, code: u16, rec: &[u8]) -> Result<()> {
        let (_, body) = named(rec).ok_or_else(|| ShxError::BadShape { shape: code, reason: "the name is not terminated".into() })?;
        self.shapes.insert(code, body.to_vec());
        Ok(())
    }
    pub fn codes(&self) -> impl Iterator<Item = u16> + '_ {
        self.shapes.keys().copied()
    }
    /// Shape number used for a character.
    pub fn code_for(&self, c: char) -> Option<u16> {
        let code = u16::try_from(c as u32).ok()?;
        // Code 10 is the line feed, not a printable character.
        if code >= 32 && self.shapes.contains_key(&code) {
            return Some(code);
        }
        // Places where shape fonts traditionally keep the drafting symbols.
        let alt = match (c, self.unicode) {
            ('°', false) => 127,
            ('±', false) => 128,
            ('⌀' | 'Ø' | '∅', false) => 129,
            ('°', true) => 256,
            ('±', true) => 257,
            ('⌀' | 'Ø' | '∅', true) => 258,
            _ => return None,
        };
        self.shapes.contains_key(&alt).then_some(alt)
    }
    /// Draw a shape; `None` when the font does not contain it.
    pub fn glyph(&self, code: u16) -> Result<Option<ShxGlyph>> {
        if !self.shapes.contains_key(&code) {
            return Ok(None);
        }
        let mut pen = Pen { font: self, p: Point::ZERO, scale: 1.0, down: true, stack: vec![], cur: None, out: vec![], steps: 0 };
        pen.run(code, 0)?;
        pen.lift();
        if !pen.p.is_finite() || pen.out.iter().flat_map(|c| &c.nodes).any(|n| !n.p.is_finite()) {
            return Err(ShxError::BadShape { shape: code, reason: "the coordinates are too large".into() });
        }
        Ok(Some(ShxGlyph { path: PathData { contours: pen.out }, end: pen.p.to_vec2() }))
    }
}

struct Pen<'a> {
    font: &'a ShxFont,
    p: Point,
    scale: f64,
    down: bool,
    stack: Vec<Point>,
    cur: Option<Contour>,
    out: Vec<Contour>,
    steps: usize,
}
/// Operands of the instruction being decoded.
struct Args<'a> {
    b: &'a [u8],
    i: usize,
    shape: u16,
}
impl Args<'_> {
    fn u8(&mut self) -> Result<u8> {
        let v = *self.b.get(self.i).ok_or_else(|| self.bad("the last instruction is incomplete"))?;
        self.i += 1;
        Ok(v)
    }
    fn i8(&mut self) -> Result<f64> {
        Ok(f64::from(self.u8()? as i8))
    }
    fn bad(&self, reason: &str) -> ShxError {
        ShxError::BadShape { shape: self.shape, reason: reason.into() }
    }
    /// `-0SC`: direction, first octant and number of octants.
    fn octants(&mut self) -> Result<(f64, f64, f64)> {
        let b = self.u8()?;
        // Compilers store the minus either as two's complement or as a sign bit. Digits above 7
        // are impossible, so the count digit tells which one it is.
        let m = match (b >= 0x80, b & 0x0F) {
            (false, _) => b,
            (true, 1..=7) => b & 0x7F,
            (true, _) => b.wrapping_neg(),
        };
        let (s, c) = ((m >> 4) & 7, m & 0x0F);
        if c > 8 {
            return Err(self.bad("an arc spans more than eight octants"));
        }
        Ok((if b >= 0x80 { -1.0 } else { 1.0 }, s.into(), if c == 0 { 8.0 } else { c.into() }))
    }
}
const HALF: [(f64, f64); 16] = [
    (1.0, 0.0),
    (1.0, 0.5),
    (1.0, 1.0),
    (0.5, 1.0),
    (0.0, 1.0),
    (-0.5, 1.0),
    (-1.0, 1.0),
    (-1.0, 0.5),
    (-1.0, 0.0),
    (-1.0, -0.5),
    (-1.0, -1.0),
    (-0.5, -1.0),
    (0.0, -1.0),
    (0.5, -1.0),
    (1.0, -1.0),
    (1.0, -0.5),
];
impl Pen<'_> {
    fn lift(&mut self) {
        self.out.extend(self.cur.take());
    }
    fn go(&mut self, d: Vec2, bulge: f64) {
        let to = self.p + d;
        if self.down && (d.x != 0.0 || d.y != 0.0) {
            let seg = if bulge == 0.0 { Segment::Line } else { Segment::Arc { bulge } };
            let from = self.p;
            let c = self.cur.get_or_insert_with(|| Contour::from_points([from], false));
            if let Some(n) = c.nodes.last_mut() {
                n.seg = seg;
            }
            c.push(to, Segment::Line);
        } else if !self.down {
            self.lift();
        }
        self.p = to;
    }
    /// Arc starting at the pen. Angles in degrees; pieces stay below a half circle.
    fn arc(&mut self, radius: f64, start: f64, sweep: f64) {
        let c = self.p - Vec2::from_angle(start.to_radians()) * radius;
        let n = (sweep.abs() / 135.0).ceil().max(1.0) as u32;
        let step = sweep / f64::from(n);
        for i in 1..=n {
            let to = c + Vec2::from_angle((start + step * f64::from(i)).to_radians()) * radius;
            self.go(to - self.p, (step / 4.0).to_radians().tan());
        }
    }
    fn run(&mut self, code: u16, depth: usize) -> Result<()> {
        let font = self.font;
        let bad = |reason: String| ShxError::BadShape { shape: code, reason };
        if depth > MAX_DEPTH {
            return Err(bad("subshapes are nested too deeply or refer to themselves".into()));
        }
        let b = font.shapes.get(&code).ok_or_else(|| bad("it is used as a subshape but missing".into()))?;
        let mut a = Args { b, i: 0, shape: code };
        let mut skip = false;
        // Some files leave out the final zero; running off the end is a normal end.
        while a.i < b.len() {
            self.steps += 1;
            if self.steps > MAX_STEPS {
                return Err(bad("it is too complex".into()));
            }
            let op = a.u8()?;
            // `draw` is false for the instruction after a "vertical text only" marker: its operands
            // are read and ignored.
            let draw = !std::mem::take(&mut skip);
            match op {
                0 if draw => break,
                0 => {}
                1 | 2 if draw => {
                    self.down = op == 1;
                    if !self.down {
                        self.lift();
                    }
                }
                1 | 2 => {}
                3 | 4 => {
                    let k = f64::from(a.u8()?);
                    if k == 0.0 {
                        return Err(a.bad("a scale factor is zero"));
                    }
                    if draw {
                        self.scale = if op == 3 { self.scale / k } else { self.scale * k };
                    }
                }
                5 if draw => {
                    if self.stack.len() >= MAX_STACK {
                        return Err(a.bad("too many saved positions"));
                    }
                    self.stack.push(self.p);
                }
                6 if draw => {
                    self.lift();
                    self.p = self.stack.pop().ok_or_else(|| a.bad("a position is restored that was never saved"))?;
                }
                5 | 6 => {}
                7 => {
                    let hi = if font.unicode { u16::from(a.u8()?) << 8 } else { 0 };
                    let sub = hi | u16::from(a.u8()?);
                    if draw {
                        self.run(sub, depth + 1)?;
                    }
                }
                8 => {
                    let d = Vec2::new(a.i8()?, a.i8()?);
                    if draw {
                        self.go(d * self.scale, 0.0);
                    }
                }
                9 => loop {
                    let d = Vec2::new(a.i8()?, a.i8()?);
                    if d == Vec2::ZERO {
                        break;
                    }
                    if draw {
                        self.go(d * self.scale, 0.0);
                    }
                },
                0xA => {
                    let r = f64::from(a.u8()?);
                    let (dir, s, n) = a.octants()?;
                    if draw {
                        self.arc(r * self.scale, s * 45.0, dir * n * 45.0);
                    }
                }
                0xB => {
                    let (so, eo) = (f64::from(a.u8()?), f64::from(a.u8()?));
                    let r = f64::from(a.u8()?) * 256.0 + f64::from(a.u8()?);
                    let (dir, s, n) = a.octants()?;
                    // Offsets are 1/256 of an octant past the boundary where the arc starts, and
                    // past the last boundary it crosses.
                    let last = if eo > 0.0 { n - 1.0 + eo / 256.0 } else { n };
                    let sweep = (last - so / 256.0) * 45.0;
                    if sweep <= 0.0 {
                        return Err(a.bad("an arc has no length"));
                    }
                    if draw {
                        self.arc(r * self.scale, s * 45.0 + dir * so * 45.0 / 256.0, dir * sweep);
                    }
                }
                0xC => {
                    let (d, k) = (Vec2::new(a.i8()?, a.i8()?), a.i8()?);
                    if draw {
                        self.go(d * self.scale, k / 127.0);
                    }
                }
                0xD => loop {
                    let d = Vec2::new(a.i8()?, a.i8()?);
                    if d == Vec2::ZERO {
                        break;
                    }
                    let k = a.i8()?;
                    if draw {
                        self.go(d * self.scale, k / 127.0);
                    }
                },
                0xE => skip = true,
                0xF => return Err(a.bad("unknown instruction 15")),
                _ => {
                    let (x, y) = HALF[usize::from(op & 15)];
                    if draw {
                        self.go(Vec2::new(x, y) * f64::from(op >> 4) * self.scale, 0.0);
                    }
                }
            }
        }
        Ok(())
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use proptest::prelude::*;
    /// `shapes` file from (code, body); shape 0 is added.
    pub(crate) fn build(above: u8, below: u8, shapes: &[(u16, &[u8])]) -> Vec<u8> {
        let mut recs = vec![(0u16, [b"TEST\0", &[above, below, 0, 0][..]].concat())];
        recs.extend(shapes.iter().map(|(c, b)| (*c, [&[0], *b].concat())));
        let mut f = b"AutoCAD-86 shapes V1.0\r\n\x1a".to_vec();
        for v in [0, recs.last().unwrap().0, recs.len() as u16] {
            f.extend(v.to_le_bytes());
        }
        for (c, b) in &recs {
            f.extend(c.to_le_bytes());
            f.extend((b.len() as u16).to_le_bytes());
        }
        recs.iter().for_each(|r| f.extend(&r.1));
        f.extend(b"EOF");
        f
    }
    fn unifont(shapes: &[(u16, &[u8])], extra: u16) -> Vec<u8> {
        let mut f = b"AutoCAD-86 unifont 1.0\r\n\x1a".to_vec();
        f.extend((shapes.len() as u16 + extra).to_le_bytes());
        let info = b"UNI\0\x06\x02\x00\x00\x00\x00";
        f.extend((info.len() as u16).to_le_bytes());
        f.extend(info);
        for (c, b) in shapes {
            f.extend(c.to_le_bytes());
            f.extend((b.len() as u16 + 1).to_le_bytes());
            f.push(0);
            f.extend(*b);
        }
        f.extend(b"EOF");
        f
    }
    fn draw(body: &[u8]) -> Result<ShxGlyph> {
        ShxFont::parse(&build(6, 2, &[(65, body), (66, &[0x10, 0])])).unwrap().glyph(65).map(Option::unwrap)
    }
    fn near(a: Vec2, x: f64, y: f64) -> bool {
        (a - Vec2::new(x, y)).hypot() < 1e-9
    }
    #[test]
    fn vectors_pen_scale_and_stack() {
        // Up 6, save, right 4 with the pen up, restore, diagonal 2, half scale right 4.
        let g = draw(&[0x64, 5, 2, 0x40, 6, 1, 0x22, 3, 2, 0x40, 4, 2, 0]).unwrap();
        assert_eq!(g.path.contours.len(), 2);
        assert!(near(g.end, 4.0, 8.0), "{:?}", g.end);
        assert_eq!(g.path.contours[0].nodes.len(), 2);
        assert_eq!(g.path.contours[1].nodes.len(), 3);
        for d in 0..16u8 {
            let e = draw(&[0x20 | d, 0]).unwrap().end;
            assert!((e.x.abs().max(e.y.abs()) - 2.0).abs() < 1e-12);
            assert!((e.atan2().to_degrees().rem_euclid(360.0) - f64::from(d) * 22.5).abs() < 5.0);
        }
    }
    #[test]
    fn displacements() {
        let g = draw(&[8, 0xFE, 3, 9, 1, 2, 3, 0xFC, 0, 0, 0x10, 0]).unwrap();
        assert!(near(g.end, 3.0, 1.0));
        assert_eq!(g.path.contours[0].nodes.len(), 5);
    }
    #[test]
    fn octant_arcs() {
        // Quarter circle from the east: centre (-2, 0).
        assert!(near(draw(&[0xA, 2, 0x02, 0]).unwrap().end, -2.0, 2.0));
        // -032: clockwise from octant 3 over two octants, in both spellings of the minus.
        let (s, c) = 135f64.to_radians().sin_cos();
        let want = (45f64.to_radians().cos() * 2.0 - c * 2.0, 45f64.to_radians().sin() * 2.0 - s * 2.0);
        for minus in [0xCE, 0xB2] {
            assert!(near(draw(&[0xA, 2, minus, 0]).unwrap().end, want.0, want.1));
        }
        let full = draw(&[0xA, 3, 0x00, 0]).unwrap();
        assert!(near(full.end, 0.0, 0.0));
        assert!((full.path.length() - 6.0 * std::f64::consts::PI).abs() < 1e-6);
        let b = full.path.bounds().unwrap();
        assert!((b.x0 + 6.0).abs() < 1e-6 && (b.y1 - 3.0).abs() < 1e-6);
    }
    #[test]
    fn fractional_arc() {
        // From 55 to 95 degrees with radius 3.
        let g = draw(&[0xB, 56, 28, 0, 3, 0x12, 0]).unwrap();
        assert!((g.path.length() - 3.0 * 40f64.to_radians()).abs() < 0.01, "{}", g.path.length());
        let want = Vec2::from_angle(95f64.to_radians()) * 3.0 - Vec2::from_angle(55f64.to_radians()) * 3.0;
        assert!((g.end - want).hypot() < 0.01);
    }
    #[test]
    fn bulge_arcs() {
        let g = draw(&[0xC, 0, 4, 127, 0xD, 4, 0, 0x81, 2, 0, 0, 0, 0, 0]).unwrap();
        assert!(near(g.end, 6.0, 4.0));
        assert!((g.path.length() - (4.0 * std::f64::consts::PI + 2.0)).abs() < 1e-6);
        // Counter-clockwise going up bulges to the right.
        assert!((g.path.contours[0].bounds().unwrap().x0).abs() < 1e-9);
    }
    #[test]
    fn vertical_only_and_subshapes() {
        let g = draw(&[0xE, 8, 9, 9, 0xE, 9, 1, 1, 0, 0, 7, 66, 0x10, 0]).unwrap();
        assert!(near(g.end, 2.0, 0.0));
    }
    #[test]
    fn unicode_fonts() {
        let shapes: &[(u16, &[u8])] = &[(0x41, &[7, 0x20, 0xAC, 0x10, 0]), (0x20AC, &[0x20, 0]), (256, &[0x10, 0])];
        for extra in [0, 1] {
            let f = ShxFont::parse(&unifont(shapes, extra)).unwrap();
            assert_eq!((f.above, f.below, f.name.as_str()), (6.0, 2.0, "UNI"));
            assert!(near(f.glyph(0x41).unwrap().unwrap().end, 3.0, 0.0));
            assert_eq!((f.code_for('€'), f.code_for('°'), f.code_for('z')), (Some(0x20AC), Some(256), None));
        }
        assert!(ShxFont::parse(&unifont(shapes, 5)).is_err());
    }
    #[test]
    fn damaged_files() {
        assert_eq!(ShxFont::parse(b"\0\x01\0\0"), Err(ShxError::NotShx));
        assert_eq!(ShxFont::parse(b"AutoCAD-86 bigfont 1.0\r\n\x1a\0\0"), Err(ShxError::BigFont));
        assert!(matches!(ShxFont::parse(b"AutoCAD-86 shapes V9.0\r\n\x1a"), Err(ShxError::Version(_))));
        let good = build(6, 2, &[(65, &[0x64, 0])]);
        for n in 0..good.len() - 3 {
            assert!(ShxFont::parse(&good[..n]).is_err(), "{n}");
        }
        for body in [&[7u8, 65, 0][..], &[7, 99, 0], &[6, 0], &[3, 0, 0], &[8, 1], &[9, 1, 1], &[0xA, 1], &[0xF], &[0xB, 0, 0, 0, 1]] {
            assert!(matches!(draw(body), Err(ShxError::BadShape { .. })), "{body:?}");
        }
        assert!(matches!(ShxFont::parse(&build(0, 0, &[])), Err(ShxError::BadShape { shape: 0, .. })));
    }
    #[test]
    fn exponential_subshapes_are_stopped() {
        let bodies: Vec<Vec<u8>> = (0..12u8).map(|i| [7, 41 + i].repeat(100)).collect();
        let mut s: Vec<(u16, &[u8])> = bodies.iter().enumerate().map(|(i, b)| (40 + i as u16, &b[..])).collect();
        s.push((52, &[0x10]));
        assert!(ShxFont::parse(&build(6, 2, &s)).unwrap().glyph(40).is_err());
    }
    proptest! {
        #[test]
        fn random_bytes_never_panic(body in proptest::collection::vec(any::<u8>(), 0..80), cut in 0usize..200, flip in 0usize..200) {
            let _ = draw(&body);
            let mut f = build(6, 2, &[(65, &body)]);
            let i = flip % f.len();
            f[i] ^= 0x55;
            f.truncate(f.len().saturating_sub(cut % 50));
            if let Ok(f) = ShxFont::parse(&f) {
                for c in f.codes().collect::<Vec<_>>() { let _ = f.glyph(c); }
            }
        }
    }
}
