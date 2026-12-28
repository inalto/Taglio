//! Tokens of a content stream. Damaged parts are skipped instead of ending the page.
use lopdf::{Dictionary, Object, Stream, StringFormat};

pub(super) enum Token {
    Operand(Object),
    Op(Vec<u8>),
    InlineImage(Stream),
}
pub(super) struct Lexer<'a> {
    b: &'a [u8],
    pub at: usize,
}
fn space(c: u8) -> bool {
    matches!(c, 0 | 9 | 10 | 12 | 13 | 32)
}
fn delimiter(c: u8) -> bool {
    b"()<>[]{}/%".contains(&c)
}
const MAX_NESTING: u32 = 32;

impl<'a> Lexer<'a> {
    pub fn new(b: &'a [u8]) -> Self {
        Self { b, at: 0 }
    }
    fn peek(&self) -> Option<u8> {
        self.b.get(self.at).copied()
    }
    fn skip_space(&mut self) {
        while let Some(c) = self.peek() {
            if c == b'%' {
                while self.peek().is_some_and(|c| c != 10 && c != 13) {
                    self.at += 1;
                }
            } else if space(c) {
                self.at += 1;
            } else {
                break;
            }
        }
    }
    fn word(&mut self) -> &'a [u8] {
        let s = self.at;
        while self.peek().is_some_and(|c| !space(c) && !delimiter(c)) {
            self.at += 1;
        }
        &self.b[s..self.at]
    }
    pub fn next(&mut self) -> Option<Token> {
        self.token(0)
    }
    fn token(&mut self, depth: u32) -> Option<Token> {
        loop {
            self.skip_space();
            let c = self.peek()?;
            let two = self.b.get(self.at + 1).copied();
            let o = match c {
                b'/' => {
                    self.at += 1;
                    Object::Name(unescape(self.word()))
                }
                b'(' => self.string(),
                b'<' if two != Some(b'<') => {
                    self.at += 1;
                    while self.peek().is_some_and(|c| c != b'>') {
                        self.at += 1;
                    }
                    self.at += 1;
                    // The bytes are never needed, only that there is a string.
                    Object::String(vec![b'?'], StringFormat::Hexadecimal)
                }
                b'[' | b'<' if depth < MAX_NESTING => {
                    self.at += if c == b'[' { 1 } else { 2 };
                    let close: &[u8] = if c == b'[' { b"]" } else { b">>" };
                    let v = self.list(close, depth);
                    if c == b'[' { Object::Array(v) } else { Object::Dictionary(dict(v)) }
                }
                _ if delimiter(c) => {
                    self.at += 1;
                    continue;
                }
                _ => {
                    let w = self.word();
                    match w {
                        b"true" => Object::Boolean(true),
                        b"false" => Object::Boolean(false),
                        b"null" => Object::Null,
                        b"BI" if depth == 0 => match self.inline_image() {
                            Some(s) => return Some(Token::InlineImage(s)),
                            None => continue,
                        },
                        _ => match number(w) {
                            Some(v) => Object::Real(v),
                            None => return Some(Token::Op(w.to_vec())),
                        },
                    }
                }
            };
            return Some(Token::Operand(o));
        }
    }
    fn list(&mut self, close: &[u8], depth: u32) -> Vec<Object> {
        let mut v = vec![];
        loop {
            self.skip_space();
            if self.b[self.at.min(self.b.len())..].starts_with(close) {
                self.at += close.len();
                return v;
            }
            match self.token(depth + 1) {
                Some(Token::Operand(o)) => v.push(o),
                Some(_) => {}
                None => return v,
            }
        }
    }
    fn string(&mut self) -> Object {
        self.at += 1;
        let (mut depth, start) = (1, self.at);
        while let Some(c) = self.peek() {
            self.at += 1;
            match c {
                b'\\' => self.at += 1,
                b'(' => depth += 1,
                b')' => {
                    depth -= 1;
                    if depth == 0 {
                        return Object::String(self.b[start..self.at - 1].to_vec(), StringFormat::Literal);
                    }
                }
                _ => {}
            }
        }
        Object::String(self.b[start.min(self.b.len())..].to_vec(), StringFormat::Literal)
    }
    fn inline_image(&mut self) -> Option<Stream> {
        let mut v = vec![];
        loop {
            match self.token(1)? {
                Token::Operand(o) => v.push(o),
                Token::Op(w) if w == b"ID" => break,
                _ => return None,
            }
        }
        self.at += 1;
        let mut d = Dictionary::new();
        for (k, o) in dict(v) {
            let key: &[u8] = match &k[..] {
                b"BPC" => b"BitsPerComponent",
                b"CS" => b"ColorSpace",
                b"D" => b"Decode",
                b"DP" => b"DecodeParms",
                b"F" => b"Filter",
                b"H" => b"Height",
                b"IM" => b"ImageMask",
                b"I" => b"Interpolate",
                b"W" => b"Width",
                k => k,
            };
            let long = |o: &Object| match o {
                Object::Name(n) => Object::Name(
                    match &n[..] {
                        b"G" => b"DeviceGray".as_slice(),
                        b"RGB" => b"DeviceRGB",
                        b"CMYK" => b"DeviceCMYK",
                        b"I" => b"Indexed",
                        b"AHx" => b"ASCIIHexDecode",
                        b"A85" => b"ASCII85Decode",
                        b"LZW" => b"LZWDecode",
                        b"Fl" => b"FlateDecode",
                        b"RL" => b"RunLengthDecode",
                        b"CCF" => b"CCITTFaxDecode",
                        b"DCT" => b"DCTDecode",
                        n => n,
                    }
                    .to_vec(),
                ),
                o => o.clone(),
            };
            let o = match &o {
                Object::Array(a) => Object::Array(a.iter().map(long).collect()),
                o => long(o),
            };
            d.set(key.to_vec(), o);
        }
        // Without a filter the length follows from the size; otherwise look for the end marker.
        let int = |k: &[u8]| d.get(k).ok().and_then(|o| o.as_float_f64().ok()).map(|v| v as usize);
        let bits = match d.get(b"ColorSpace") {
            Ok(Object::Name(n)) if n == b"DeviceRGB" => 3,
            Ok(Object::Name(n)) if n == b"DeviceCMYK" => 4,
            _ => 1,
        } * int(b"BitsPerComponent").unwrap_or(1);
        let from = self.at.min(self.b.len());
        let raw = if d.has(b"Filter") { 0 } else { int(b"Width")?.checked_mul(bits)?.div_ceil(8).checked_mul(int(b"Height")?)? };
        let rest = self.b.get(from.checked_add(raw)?..).unwrap_or(&[]);
        let end = (0..rest.len()).find(|&i| {
            rest[i..].starts_with(b"EI")
                && (i == 0 || space(rest[i - 1]))
                && rest[i + 2..]
                    .iter()
                    .take(12)
                    .enumerate()
                    .all(|(k, c)| if k == 0 { space(*c) } else { space(*c) || (32..127).contains(c) })
        });
        let end = from + raw + end?;
        self.at = end + 2;
        Some(Stream::new(d, self.b[from..end].to_vec()))
    }
}
fn dict(v: Vec<Object>) -> Dictionary {
    let mut d = Dictionary::new();
    let mut it = v.into_iter();
    while let (Some(k), Some(o)) = (it.next(), it.next()) {
        if let Object::Name(k) = k {
            d.set(k, o);
        }
    }
    d
}
fn unescape(n: &[u8]) -> Vec<u8> {
    let mut v = vec![];
    let mut i = 0;
    while i < n.len() {
        let hex = n
            .get(i + 1..i + 3)
            .filter(|_| n[i] == b'#')
            .and_then(|h| std::str::from_utf8(h).ok())
            .and_then(|h| u8::from_str_radix(h, 16).ok());
        v.push(hex.unwrap_or(n[i]));
        i += if hex.is_some() { 3 } else { 1 };
    }
    v
}
fn number(w: &[u8]) -> Option<f64> {
    if !w.iter().all(|c| c.is_ascii_digit() || b"+-.".contains(c)) || !w.iter().any(u8::is_ascii_digit) {
        return None;
    }
    let s = std::str::from_utf8(w).ok()?;
    // Some writers produce "--5" or "1.5-3"; read what other viewers read.
    s.parse().ok().or_else(|| {
        let neg = s.starts_with('-');
        let t = s.trim_start_matches(['-', '+']);
        let t = &t[..t.find(['-', '+']).unwrap_or(t.len())];
        t.parse::<f64>().ok().map(|v| if neg { -v } else { v })
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    fn show(s: &[u8]) -> String {
        let mut l = Lexer::new(s);
        let mut out = vec![];
        while let Some(t) = l.next() {
            out.push(match t {
                Token::Op(o) => String::from_utf8_lossy(&o).into_owned(),
                Token::Operand(o) => match o {
                    Object::Real(v) => v.to_string(),
                    Object::Array(a) => format!("[{}]", a.len()),
                    Object::Dictionary(d) => format!("<{}>", d.len()),
                    o => o.enum_variant().into(),
                },
                Token::InlineImage(s) => format!("img{}", s.content.len()),
            });
        }
        out.join(" ")
    }
    #[test]
    fn tokens() {
        assert_eq!(
            show(b"q 1 -.5 +2. m% c\n[(a(b)\\)) 3 <41>]TJ /A#20b gs<</X 1/Y[2]>>BDC f* Q"),
            "q 1 -0.5 2 m [3] TJ Name gs <2> BDC f* Q"
        );
        assert_eq!(show(b"--5 1.5-3 ) } w"), "-5 1.5 w");
        assert_eq!(show(b"BI /W 2 /H 1 /BPC 8 /CS /G ID EI\nEI Q"), "img3 Q");
        assert_eq!(show(b"BI /W 2 /H 1 ID"), "");
        assert_eq!(show(b"(abc"), "String");
        assert_eq!(show(&b"[".repeat(5000)), "[1]");
    }
}
