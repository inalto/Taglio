//! Barcodes as merged outlines, one closed contour per connected group of modules.
use crate::{TextEngine, VariableError, variables};
use rxing::common::{BitMatrix, CharacterSet};
use rxing::oned::{CodaBarWriter, Code39Writer, Code93Writer, Code128Writer, EAN8Writer, EAN13Writer, ITFWriter, OneDimensionalCodeWriter};
use rxing::{BarcodeFormat, EncodeHints, Exceptions, Writer};
use taglio_document::resolve::VariableContext;
use taglio_document::{BarcodeShape, HAlign, Symbology, TextShape};
use taglio_geometry::boolean::{self, Join};
use taglio_geometry::{Affine, Contour, PathData, Point, Rect};

#[derive(Debug, Clone, PartialEq, thiserror::Error)]
pub enum BarcodeError {
    #[error(transparent)]
    Variable(#[from] VariableError),
    #[error("the barcode has no content")]
    Empty,
    #[error("{code} cannot encode {ch:?}; {hint}")]
    Character { code: &'static str, ch: char, hint: &'static str },
    #[error("{code} needs {want}, but the content has {got} character(s)")]
    Length { code: &'static str, want: &'static str, got: usize },
    #[error("the check digit of this {code} code should be {want}, not {got}; leave it out to have it calculated")]
    Checksum { code: &'static str, want: char, got: char },
    #[error("{code} cannot hold this content ({reason}); shorten it or use another code")]
    TooLong { code: &'static str, reason: String },
    #[error("the barcode size must be positive")]
    Size,
    #[error("the barcode text could not be drawn: {0}")]
    Text(String),
}
type Result<T> = std::result::Result<T, BarcodeError>;

pub fn name(s: Symbology) -> &'static str {
    match s {
        Symbology::Qr => "QR code",
        Symbology::DataMatrix => "Data Matrix",
        Symbology::Aztec => "Aztec",
        Symbology::Pdf417 => "PDF417",
        Symbology::Code128 => "Code 128",
        Symbology::Code39 => "Code 39",
        Symbology::Code93 => "Code 93",
        Symbology::Ean13 => "EAN-13",
        Symbology::Ean8 => "EAN-8",
        Symbology::UpcA => "UPC-A",
        Symbology::Itf => "Interleaved 2 of 5",
        Symbology::Codabar => "Codabar",
    }
}
pub fn is_2d(s: Symbology) -> bool {
    matches!(s, Symbology::Qr | Symbology::DataMatrix | Symbology::Aztec | Symbology::Pdf417)
}

/// Dark modules without quiet zone, row by row from the top. Linear codes have a single row.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Modules {
    pub width: usize,
    pub height: usize,
    pub dark: Vec<bool>,
}
impl Modules {
    pub fn get(&self, x: usize, y: usize) -> bool {
        self.dark[y * self.width + x]
    }
    fn from_matrix(m: &BitMatrix) -> Option<Self> {
        // Trim whatever margin the encoder added.
        let [x0, y0, w, h] = m.getEnclosingRectangle()?;
        let dark = (y0..y0 + h).flat_map(|y| (x0..x0 + w).map(move |x| (x, y))).map(|(x, y)| m.get(x, y)).collect();
        Some(Self { width: w as usize, height: h as usize, dark })
    }
}
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Symbol {
    pub modules: Modules,
    /// Content as encoded, including a calculated check digit.
    pub content: String,
}

/// Check digit of EAN and UPC codes: weights 3 and 1 alternate from the right.
fn check_digit(digits: &str) -> char {
    let sum: u32 = digits.bytes().rev().enumerate().map(|(i, b)| u32::from(b - b'0') * if i % 2 == 0 { 3 } else { 1 }).sum();
    char::from(b'0' + ((10 - sum % 10) % 10) as u8)
}
fn only(code: &'static str, s: &str, ok: impl Fn(char) -> bool, hint: &'static str) -> Result<()> {
    s.chars().find(|c| !ok(*c)).map_or(Ok(()), |ch| Err(BarcodeError::Character { code, ch, hint }))
}
fn retail(code: &'static str, s: &str, len: usize, want: &'static str) -> Result<String> {
    only(code, s, |c| c.is_ascii_digit(), "only digits are allowed")?;
    if s.len() + 1 != len && s.len() != len {
        return Err(BarcodeError::Length { code, want, got: s.len() });
    }
    let c = check_digit(&s[..len - 1]);
    match s.chars().nth(len - 1) {
        Some(got) if got != c => Err(BarcodeError::Checksum { code, want: c, got }),
        _ => Ok(format!("{}{c}", &s[..len - 1])),
    }
}
/// Validate the content and add what is missing.
fn normalize(sym: Symbology, s: &str) -> Result<String> {
    let code = name(sym);
    if s.is_empty() {
        return Err(BarcodeError::Empty);
    }
    // More digits than the largest symbol holds. The encoder needs very long to find that out itself.
    let max = match sym {
        Symbology::Qr => 7089,
        Symbology::DataMatrix => 3116,
        Symbology::Aztec => 3832,
        Symbology::Pdf417 => 2710,
        _ => 80,
    };
    let count = s.chars().count();
    if count > max {
        return Err(BarcodeError::TooLong { code, reason: format!("{count} characters, at most {max} are possible") });
    }
    let printable = |c: char| (' '..='~').contains(&c);
    match sym {
        Symbology::Ean13 => return retail(code, s, 13, "12 digits, or 13 with the check digit"),
        Symbology::Ean8 => return retail(code, s, 8, "7 digits, or 8 with the check digit"),
        Symbology::UpcA => return retail(code, s, 12, "11 digits, or 12 with the check digit"),
        Symbology::Itf => {
            only(code, s, |c| c.is_ascii_digit(), "only digits are allowed")?;
            if !s.len().is_multiple_of(2) {
                return Err(BarcodeError::Length { code, want: "an even number of digits (add a leading zero)", got: s.len() });
            }
        }
        Symbology::Code39 => {
            let ok = |c: char| c.is_ascii_uppercase() || c.is_ascii_digit() || "-. $/+%".contains(c);
            only(code, s, ok, "use capitals, digits and - . $ / + % or space, or choose Code 128")?;
        }
        Symbology::Code93 | Symbology::Code128 => only(code, s, printable, "only unaccented letters, digits and punctuation are allowed")?,
        Symbology::Codabar => {
            let guard = |c: char| matches!(c, 'A'..='D');
            let (first, last) = (s.starts_with(guard), s.ends_with(guard) && s.len() > 1);
            let body = &s[usize::from(first)..s.len() - usize::from(last)];
            only(
                code,
                body,
                |c| c.is_ascii_digit() || "-$:/.+".contains(c),
                "use digits and - $ : / . +, optionally between start and stop letters A to D",
            )?;
            if first != last || body.is_empty() {
                return Err(BarcodeError::Length {
                    code,
                    want: "both a start and a stop letter, or neither, around at least one digit",
                    got: s.len(),
                });
            }
            return Ok(if first { s.into() } else { format!("A{s}A") });
        }
        _ => {}
    }
    Ok(s.into())
}
fn matrix(sym: Symbology, s: &str) -> std::result::Result<Option<Modules>, Exceptions> {
    // Non-ASCII text is marked as UTF-8 instead of relying on the reader's default.
    let charset = (!s.is_ascii()).then(|| "UTF-8".to_string());
    let hints = EncodeHints { CharacterSet: charset.clone(), Margin: Some("0".into()), ..Default::default() };
    let row = |bits: Vec<bool>| Some(Modules { width: bits.len(), height: 1, dark: bits });
    Ok(match sym {
        Symbology::Qr => {
            let hints = EncodeHints { ErrorCorrection: Some("M".into()), ..hints };
            Modules::from_matrix(&rxing::qrcode::QRCodeWriter.encode_with_hints(s, &BarcodeFormat::QR_CODE, 0, 0, &hints)?)
        }
        Symbology::DataMatrix => {
            let shape = rxing::datamatrix::encoder::SymbolShapeHint::FORCE_SQUARE;
            // Only the compacting encoder honours the character set.
            let hints = EncodeHints { DataMatrixShape: Some(shape), DataMatrixCompact: charset.is_some().then_some(true), ..hints };
            Modules::from_matrix(&rxing::datamatrix::DataMatrixWriter.encode_with_hints(s, &BarcodeFormat::DATA_MATRIX, 0, 0, &hints)?)
        }
        Symbology::Aztec => Modules::from_matrix(&rxing::aztec::AztecWriter.encode_with_hints(s, &BarcodeFormat::AZTEC, 0, 0, &hints)?),
        Symbology::Pdf417 => {
            let mut e = rxing::pdf417::encoder::PDF417::new();
            e.setEncoding(charset.is_some().then_some(CharacterSet::UTF8));
            e.generateBarcodeLogic(s, 2)?;
            // Rows are four modules high; the encoder returns them bottom-up.
            e.getBarcodeMatrix().as_ref().map(|m| {
                let rows = m.getScaledMatrix(1, 4);
                Modules {
                    width: rows.first().map_or(0, Vec::len),
                    height: rows.len(),
                    dark: rows.iter().rev().flatten().map(|b| *b == 1).collect(),
                }
            })
        }
        Symbology::Code128 => row(Code128Writer.encode_oned(s)?),
        Symbology::Code39 => row(Code39Writer.encode_oned(s)?),
        Symbology::Code93 => row(Code93Writer.encode_oned(s)?),
        Symbology::Ean13 => row(EAN13Writer.encode_oned(s)?),
        // UPC-A is EAN-13 with a leading zero.
        Symbology::UpcA => row(EAN13Writer.encode_oned(&format!("0{s}"))?),
        Symbology::Ean8 => row(EAN8Writer.encode_oned(s)?),
        Symbology::Itf => row(ITFWriter.encode_oned(s)?),
        Symbology::Codabar => row(CodaBarWriter.encode_oned(s)?),
    })
}
/// Encode content whose variables have already been resolved.
pub fn encode(sym: Symbology, content: &str) -> Result<Symbol> {
    let content = normalize(sym, content)?;
    let fail = |reason: String| BarcodeError::TooLong { code: name(sym), reason };
    // The encoder is third-party code fed with user data; a bug there must not take the app down.
    let m = std::panic::catch_unwind(|| matrix(sym, &content)).map_err(|_| fail("the encoder failed".into()))?;
    let mut modules = m.map_err(|e| fail(e.to_string()))?.filter(|m| m.width > 0).ok_or_else(|| fail("nothing was encoded".into()))?;
    if modules.height == 1 {
        // Drop light modules at the ends so that the bars fill the requested width.
        let first = modules.dark.iter().position(|b| *b).unwrap_or(0);
        let last = modules.dark.iter().rposition(|b| *b).unwrap_or(modules.width - 1);
        modules = Modules { width: last + 1 - first, height: 1, dark: modules.dark[first..=last].to_vec() };
    }
    Ok(Symbol { modules, content })
}

/// Outline the dark cells of a grid whose lines are at `xs` and `ys` (row 0 at the bottom).
/// Outer boundaries run counter-clockwise, holes clockwise. Cells that only share a corner stay
/// in separate loops.
fn trace(xs: &[f64], ys: &[f64], dark: impl Fn(usize, usize) -> bool) -> PathData {
    let (w, h) = (xs.len() - 1, ys.len() - 1);
    let at = |x: isize, y: isize| x >= 0 && y >= 0 && (x as usize) < w && (y as usize) < h && dark(x as usize, y as usize);
    const DIR: [(isize, isize); 4] = [(1, 0), (0, 1), (-1, 0), (0, -1)];
    // An edge leaves (x, y) in direction d when it has dark on its left and light on its right.
    let edge = |x: isize, y: isize, d: usize| {
        let (l, r) = match d {
            0 => ((x, y), (x, y - 1)),
            1 => ((x - 1, y), (x, y)),
            2 => ((x - 1, y - 1), (x - 1, y)),
            _ => ((x, y - 1), (x - 1, y - 1)),
        };
        at(l.0, l.1) && !at(r.0, r.1)
    };
    let mut seen = vec![false; (w + 1) * (h + 1)];
    let mut contours = vec![];
    // Every loop has an edge to the right, and the first one met in this order starts at a corner.
    for y0 in 0..=h as isize {
        for x0 in 0..w as isize {
            if seen[y0 as usize * (w + 1) + x0 as usize] || !edge(x0, y0, 0) {
                continue;
            }
            let (mut x, mut y, mut d) = (x0, y0, 0);
            let mut pts = vec![];
            loop {
                pts.push(Point::new(xs[x as usize], ys[y as usize]));
                // Follow the side until it turns; turning left first keeps diagonal cells apart.
                let next = loop {
                    if d == 0 {
                        seen[y as usize * (w + 1) + x as usize] = true;
                    }
                    (x, y) = (x + DIR[d].0, y + DIR[d].1);
                    match [(d + 1) % 4, d, (d + 3) % 4].into_iter().find(|n| edge(x, y, *n)) {
                        Some(n) if n == d => {}
                        Some(n) => break n,
                        None => break d,
                    }
                };
                if next == d || ((x, y) == (x0, y0) && next == 0) {
                    break;
                }
                d = next;
            }
            contours.push(Contour::from_points(pts, true));
        }
    }
    PathData { contours }
}

/// Text under a linear code as closed outlines of the engraving font, so that it can be filled
/// together with the bars.
fn caption(content: &str, width: f64, cap: f64) -> Result<PathData> {
    let t = TextShape {
        text: String::new(),
        font: crate::stroke::FAMILY.into(),
        height: cap,
        h_align: HAlign::Center,
        letter_spacing: 15.0,
        ..Default::default()
    };
    let pen = cap * 0.06;
    let lines = |e: String| BarcodeError::Text(e);
    let mut p = TextEngine::empty().layout(&t, content).map_err(|e| lines(e.to_string()))?;
    let Some(b) = p.bounds() else { return Ok(p) };
    let k = ((width - 2.0 * pen) / b.width().max(1e-9)).min(1.0);
    p.transform(Affine::scale_non_uniform(k, 1.0) * Affine::translate((-b.center().x, 0.0)));
    boolean::stroke(&p, pen, Join::Round, cap / 200.0).map_err(|e| lines(e.to_string()))
}
struct Layout {
    symbol: Symbol,
    /// Module size.
    mx: f64,
    /// Extent of the modules.
    bars: Rect,
    /// Room for the caption below the bars.
    band: f64,
}
fn layout(b: &BarcodeShape, ctx: &VariableContext) -> Result<Layout> {
    if !(b.width > 0.0 && b.height > 0.0 && b.width.is_finite() && b.height.is_finite()) {
        return Err(BarcodeError::Size);
    }
    let symbol = encode(b.symbology, &variables::resolve(&b.content, ctx, b.variable_offset)?)?;
    let (w, h) = (symbol.modules.width as f64, symbol.modules.height as f64);
    if is_2d(b.symbology) {
        let m = (b.width / w).min(b.height / h);
        return Ok(Layout { symbol, mx: m, bars: Rect::new(-w * m / 2.0, -h * m / 2.0, w * m / 2.0, h * m / 2.0), band: 0.0 });
    }
    let band = if b.human_readable { b.height * 0.22 } else { 0.0 };
    let (x, y) = (b.width / 2.0, b.height / 2.0);
    Ok(Layout { symbol, mx: b.width / w, bars: Rect::new(-x, -y + band, x, y), band })
}
/// Extent including caption and quiet zone.
pub fn bounds_with_quiet_zone(b: &BarcodeShape, ctx: &VariableContext) -> Result<Rect> {
    let l = layout(b, ctx)?;
    let q = l.mx * f64::from(b.quiet_zone);
    Ok(Rect::new(l.bars.x0, l.bars.y0 - l.band, l.bars.x1, l.bars.y1).inflate(q, q))
}
/// Closed outlines centred on the local origin; fill them with the even-odd rule.
pub fn outline(b: &BarcodeShape, ctx: &VariableContext) -> Result<PathData> {
    let l = layout(b, ctx)?;
    let m = &l.symbol.modules;
    let line = |a: f64, z: f64, n: usize| -> Vec<f64> { (0..=n).map(|i| a + (z - a) * i as f64 / n as f64).collect() };
    let (mut xs, mut ys) = (line(l.bars.x0, l.bars.x1, m.width), line(l.bars.y0, l.bars.y1, m.height));
    let mut text = if l.band > 0.0 { caption(&l.symbol.content, b.width, l.band * 0.58)? } else { PathData::default() };
    // From the bars down: a gap, the capitals, then room for descenders.
    text.transform(Affine::translate((0.0, l.bars.y0 - l.band * 0.76)));
    let mut out = if b.inverted {
        let q = l.mx * f64::from(b.quiet_zone);
        // One extra cell on every side; without quiet zone and caption they have no size and are left out.
        let (left, below) = (usize::from(q > 0.0), usize::from(q + l.band > 0.0));
        let (x0, x1, y0, y1) = (l.bars.x0 - q, l.bars.x1 + q, l.bars.y0 - q - l.band, l.bars.y1 + q);
        if left > 0 {
            xs.insert(0, x0);
            xs.push(x1);
            ys.push(y1);
        }
        if below > 0 {
            ys.insert(0, y0);
        }
        trace(&xs, &ys, |x, y| {
            let inside = (left..left + m.width).contains(&x) && (below..below + m.height).contains(&y);
            !(inside && m.get(x - left, m.height - 1 - (y - below)))
        })
    } else {
        trace(&xs, &ys, |x, y| m.get(x, m.height - 1 - y))
    };
    if b.inverted {
        text.contours.iter_mut().for_each(Contour::reverse);
    }
    out.contours.extend(text.contours);
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;
    use proptest::prelude::*;
    use rxing::DecodeHints;
    use taglio_geometry::Polyline;
    const ALL: [(Symbology, BarcodeFormat, &str); 12] = [
        (Symbology::Qr, BarcodeFormat::QR_CODE, "TAGLIO https://example.org/?a=1&b=2"),
        (Symbology::DataMatrix, BarcodeFormat::DATA_MATRIX, "Taglio 0123456789 abc"),
        (Symbology::Aztec, BarcodeFormat::AZTEC, "Taglio 0123456789 abc"),
        (Symbology::Pdf417, BarcodeFormat::PDF_417, "Taglio PDF417 0123456789 abc"),
        (Symbology::Code128, BarcodeFormat::CODE_128, "Taglio-123456"),
        (Symbology::Code39, BarcodeFormat::CODE_39, "TAGLIO-39 $5"),
        (Symbology::Code93, BarcodeFormat::CODE_93, "Taglio 93"),
        (Symbology::Ean13, BarcodeFormat::EAN_13, "400638133393"),
        (Symbology::Ean8, BarcodeFormat::EAN_8, "7351353"),
        (Symbology::UpcA, BarcodeFormat::UPC_A, "03600029145"),
        (Symbology::Itf, BarcodeFormat::ITF, "00012345678905"),
        (Symbology::Codabar, BarcodeFormat::CODABAR, "40156-1"),
    ];
    fn shape(s: Symbology, content: &str) -> BarcodeShape {
        let (width, height) = if is_2d(s) { (30.0, 30.0) } else { (50.0, 20.0) };
        BarcodeShape { symbology: s, content: content.into(), width, height, ..Default::default() }
    }
    fn draw(b: &BarcodeShape) -> PathData {
        outline(b, &VariableContext::default()).unwrap()
    }
    /// Even-odd coverage of the point.
    fn inked(polys: &[Polyline], p: Point) -> bool {
        polys.iter().filter(|c| c.contains(p)).count() % 2 == 1
    }
    /// Render the geometry and read it back with an independent decoder.
    fn scan(b: &BarcodeShape, format: BarcodeFormat) -> String {
        let polys = draw(b).flatten(0.01);
        let l = layout(b, &VariableContext::default()).unwrap();
        let px = l.mx / 3.0;
        let quiet = 12.0 * l.mx;
        let area = Rect::new(l.bars.x0, l.bars.y0 - l.band, l.bars.x1, l.bars.y1).inflate(quiet, quiet);
        let (w, h) = ((area.width() / px).round() as u32, (area.height() / px).round() as u32);
        let q = l.mx * f64::from(b.quiet_zone);
        let plate = Rect::new(l.bars.x0, l.bars.y0 - l.band, l.bars.x1, l.bars.y1).inflate(q, q);
        let luma = (0..h)
            .flat_map(|y| (0..w).map(move |x| (x, y)))
            .map(|(x, y)| Point::new(area.x0 + (f64::from(x) + 0.5) * px, area.y1 - (f64::from(y) + 0.5) * px))
            .map(|p| if if b.inverted { plate.contains(p) && !inked(&polys, p) } else { inked(&polys, p) } { 0 } else { 255 })
            .collect();
        let mut hints = DecodeHints { TryHarder: Some(true), ..Default::default() };
        rxing::helpers::detect_in_luma_with_hints(luma, w, h, Some(format), &mut hints)
            .unwrap_or_else(|e| panic!("{format:?}: {e}"))
            .getText()
            .to_string()
    }
    fn expected(s: Symbology, content: &str) -> String {
        match s {
            Symbology::Codabar => content.into(),
            _ => normalize(s, content).unwrap(),
        }
    }
    #[test]
    fn geometry_decodes_for_every_symbology() {
        for (s, f, c) in ALL {
            assert_eq!(scan(&shape(s, c), f), expected(s, c), "{s:?}");
        }
    }
    #[test]
    fn inverted_and_captioned_codes_decode() {
        for (s, f, c) in ALL {
            let b = BarcodeShape { inverted: true, human_readable: true, ..shape(s, c) };
            assert_eq!(scan(&b, f), expected(s, c), "{s:?}");
            assert_eq!(scan(&BarcodeShape { inverted: false, ..b }, f), expected(s, c), "{s:?}");
        }
    }
    #[test]
    fn accented_text_in_2d_codes() {
        for (s, f, _) in &ALL[..4] {
            assert_eq!(scan(&shape(*s, "Città 5 € 日本"), *f), "Città 5 € 日本", "{s:?}");
        }
    }
    #[test]
    fn geometry_matches_modules() {
        for (s, _, c) in ALL {
            let b = shape(s, c);
            let polys = draw(&b).flatten(0.01);
            let l = layout(&b, &VariableContext::default()).unwrap();
            let m = &l.symbol.modules;
            let my = l.bars.height() / m.height as f64;
            for y in 0..m.height {
                for x in 0..m.width {
                    let p = Point::new(l.bars.x0 + (x as f64 + 0.5) * l.mx, l.bars.y1 - (y as f64 + 0.5) * my);
                    assert_eq!(inked(&polys, p), m.get(x, y), "{s:?} {x} {y}");
                }
            }
            let area: f64 = polys.iter().map(Polyline::signed_area).sum();
            let want = m.dark.iter().filter(|d| **d).count() as f64 * l.mx * my;
            assert!((area - want).abs() < 1e-6 * want, "{s:?}");
        }
    }
    #[test]
    fn size_and_centre() {
        for (s, _, c) in ALL {
            let b = shape(s, c);
            let r = draw(&b).bounds().unwrap();
            assert!(r.center().to_vec2().hypot() < 1e-9, "{s:?}");
            assert!(r.width() <= b.width + 1e-9 && r.height() <= b.height + 1e-9);
            assert!((r.width() - b.width).abs() < 1e-9 || (r.height() - b.height).abs() < 1e-9);
            let r = draw(&BarcodeShape { human_readable: true, ..b.clone() }).bounds().unwrap();
            assert!(r.y0 >= -b.height / 2.0 - 1e-6 && r.width() <= b.width + 1e-6, "{s:?} {r:?}");
            let i = BarcodeShape { inverted: true, ..b };
            let (r, q) = (draw(&i).bounds().unwrap(), bounds_with_quiet_zone(&i, &VariableContext::default()).unwrap());
            assert!((r.x0 - q.x0).abs() < 1e-9 && (r.y1 - q.y1).abs() < 1e-9);
        }
    }
    #[test]
    fn inverted_without_quiet_zone() {
        let b = BarcodeShape { inverted: true, quiet_zone: 0, ..shape(Symbology::Qr, "A") };
        let full: f64 = draw(&BarcodeShape { inverted: false, ..b.clone() }).flatten(0.01).iter().map(Polyline::signed_area).sum();
        let inv: f64 = draw(&b).flatten(0.01).iter().map(Polyline::signed_area).sum();
        assert!((full + inv - 900.0).abs() < 1e-6, "{full} {inv}");
        assert!(!draw(&BarcodeShape { quiet_zone: 0, inverted: true, ..shape(Symbology::Ean8, "7351353") }).is_empty());
    }
    #[test]
    fn validation() {
        let e = |s, c: &str| encode(s, c).unwrap_err();
        assert_eq!(encode(Symbology::Ean13, "400638133393").unwrap().content, "4006381333931");
        assert_eq!(encode(Symbology::Ean8, "73513537").unwrap().content, "73513537");
        assert_eq!(encode(Symbology::UpcA, "03600029145").unwrap().content, "036000291452");
        assert_eq!(e(Symbology::Ean13, "4006381333932"), BarcodeError::Checksum { code: "EAN-13", want: '1', got: '2' });
        assert!(matches!(e(Symbology::Ean8, "123"), BarcodeError::Length { got: 3, .. }));
        assert!(matches!(e(Symbology::Ean13, "40063813339x"), BarcodeError::Character { ch: 'x', .. }));
        assert!(matches!(e(Symbology::Itf, "123"), BarcodeError::Length { .. }));
        assert!(matches!(e(Symbology::Code39, "abc"), BarcodeError::Character { ch: 'a', .. }));
        assert!(matches!(e(Symbology::Code39, "A*"), BarcodeError::Character { ch: '*', .. }));
        // This character is a control code inside the encoder and must not slip through.
        assert!(matches!(e(Symbology::Code128, "a\u{f1}o"), BarcodeError::Character { .. }));
        for c in ["A12", "12B", "A", "AB", "1E2", "è12"] {
            assert!(encode(Symbology::Codabar, c).is_err(), "{c}");
        }
        assert_eq!(encode(Symbology::Codabar, "B12C").unwrap().content, "B12C");
        for (s, _, _) in ALL {
            assert_eq!(e(s, ""), BarcodeError::Empty);
            assert!(encode(s, &"12".repeat(4000)).is_err(), "{s:?}");
            assert!(is_2d(s) || encode(s, &"12".repeat(41)).is_err(), "{s:?}");
        }
        let none = VariableContext::default();
        assert_eq!(outline(&BarcodeShape { width: 0.0, ..Default::default() }, &none), Err(BarcodeError::Size));
        assert!(matches!(outline(&shape(Symbology::Qr, "{x}"), &none), Err(BarcodeError::Variable(_))));
    }
    #[test]
    fn full_and_overfull_2d_codes() {
        for (s, _, _) in &ALL[..4] {
            for n in [1000, 2300, 3000] {
                let r = encode(*s, &"aB".repeat(n / 2));
                assert!(r.is_ok() || matches!(r, Err(BarcodeError::TooLong { .. })), "{s:?} {n}");
            }
        }
    }
    #[test]
    fn ean13_golden() {
        // Left digits "006381" with the parity of 4, right digits "333931".
        let m = encode(Symbology::Ean13, "4006381333931").unwrap().modules;
        let bits: String = m.dark.iter().map(|b| if *b { '1' } else { '0' }).collect();
        let want = [
            "101", "0001101", "0100111", "0101111", "0111101", "0001001", "0110011", "01010", "1000010", "1000010", "1000010", "1110100",
            "1000010", "1100110", "101",
        ];
        assert_eq!(bits, want.concat());
    }
    #[test]
    fn variables_are_resolved() {
        let mut ctx = VariableContext::default();
        ctx.sources.current = 7;
        let b = BarcodeShape { variable_offset: 2, ..shape(Symbology::Code128, "SN{serial:05}") };
        assert_eq!(outline(&b, &ctx).unwrap(), draw(&shape(Symbology::Code128, "SN00009")));
    }
    #[test]
    fn diagonal_modules_stay_separate() {
        let p = trace(&[0., 1., 2.], &[0., 1., 2.], |x, y| x == y);
        assert_eq!(p.contours.len(), 2);
        assert!(p.contours.iter().all(|c| c.nodes.len() == 4));
        let ring = trace(&[0., 1., 2., 3.], &[0., 1., 2., 3.], |x, y| (x, y) != (1, 1));
        assert_eq!(ring.contours.iter().map(|c| c.signed_area()).collect::<Vec<_>>(), [9.0, -1.0]);
    }
    proptest! {
        #![proptest_config(ProptestConfig::with_cases(48))]
        #[test]
        fn tracing_reproduces_any_grid(w in 1usize..9, h in 1usize..9, bits in proptest::collection::vec(any::<bool>(), 64)) {
            let line = |n: usize| (0..=n).map(|i| i as f64).collect::<Vec<_>>();
            let p = trace(&line(w), &line(h), |x, y| bits[y * 8 + x]);
            let polys = p.flatten(0.01);
            for y in 0..h { for x in 0..w {
                prop_assert_eq!(inked(&polys, Point::new(x as f64 + 0.5, y as f64 + 0.5)), bits[y * 8 + x]);
            }}
            // No collinear vertices remain.
            for c in &polys { let n = c.pts.len(); for i in 0..n {
                prop_assert!((c.pts[(i + 1) % n] - c.pts[i]).cross(c.pts[(i + 2) % n] - c.pts[(i + 1) % n]) != 0.0);
            }}
        }
        #[test]
        fn encoders_never_panic(t in ".{0,40}", d in "[0-9]{0,20}") {
            for (s, _, _) in ALL { let _ = encode(s, &t); let _ = encode(s, &d); }
        }
        #[test]
        fn printable_text_scans(t in "[ -z]{1,24}") {
            for (s, f, _) in ALL.iter().filter(|a| is_2d(a.0) || a.0 == Symbology::Code128) {
                let b = BarcodeShape { content: t.replace('{', "{{"), ..shape(*s, "") };
                prop_assert_eq!(scan(&b, *f), t.clone(), "{:?}", s);
            }
        }
    }
}
