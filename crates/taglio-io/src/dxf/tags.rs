//! Splitting a DXF file into records of group code and value.
use crate::build::decode_text;
use crate::{Result, malformed};

pub(super) const BINARY: &[u8] = b"AutoCAD Binary DXF\r\n\x1a\0";

pub(super) struct Tag {
    pub code: i32,
    pub value: String,
}
/// A record: everything from one group code 0 to the next.
pub(super) struct Record {
    pub kind: String,
    pub tags: Vec<Tag>,
}
impl Record {
    pub fn str(&self, code: i32) -> Option<&str> {
        self.tags.iter().find(|t| t.code == code).map(|t| t.value.as_str())
    }
    pub fn num(&self, code: i32) -> Option<f64> {
        self.str(code).and_then(number)
    }
    pub fn int(&self, code: i32) -> Option<i64> {
        self.num(code).map(|v| v as i64)
    }
    pub fn all(&self, code: i32) -> impl Iterator<Item = f64> + '_ {
        self.tags.iter().filter(move |t| t.code == code).filter_map(|t| number(&t.value))
    }
    /// Points whose X has this code and whose Y has the code + 10.
    pub fn points(&self, code: i32) -> Vec<taglio_geometry::Point> {
        self.all(code).zip(self.all(code + 10)).map(taglio_geometry::Point::from).collect()
    }
    pub fn point(&self, code: i32) -> Option<taglio_geometry::Point> {
        Some((self.num(code)?, self.num(code + 10)?).into())
    }
}
pub(super) fn number(s: &str) -> Option<f64> {
    s.trim().parse().ok().filter(|v: &f64| v.is_finite())
}
pub(super) struct Records {
    pub list: Vec<Record>,
    /// Where reading stopped when the file is damaged.
    pub damage: Option<String>,
}

pub(super) fn parse(bytes: &[u8]) -> Result<Records> {
    let mut list: Vec<Record> = vec![];
    let mut push = |code: i32, value: String| {
        if code == 0 {
            list.push(Record { kind: value.trim().to_ascii_uppercase(), tags: vec![] });
        } else if let Some(r) = list.last_mut() {
            r.tags.push(Tag { code, value });
        }
    };
    let damage = match bytes.strip_prefix(BINARY) {
        Some(b) => binary(b, &mut push),
        None => ascii(&decode_text(bytes), &mut push),
    };
    let ended = list.last().is_some_and(|r| r.kind == "EOF");
    let damage = damage.or_else(|| (!ended).then(|| "the end marker is missing".into()));
    if !list.iter().any(|r| r.kind == "SECTION") {
        return Err(malformed("DXF", damage.unwrap_or_else(|| "it has no sections".into())));
    }
    Ok(Records { list, damage })
}
fn ascii(text: &str, push: &mut dyn FnMut(i32, String)) -> Option<String> {
    let mut lines = text.lines().enumerate();
    while let Some((n, code)) = lines.next() {
        if code.trim().is_empty() && lines.clone().all(|l| l.1.trim().is_empty()) {
            return None;
        }
        let Ok(code) = code.trim().parse::<i32>() else {
            return Some(format!("line {} is not a group code", n + 1));
        };
        let Some((_, value)) = lines.next() else {
            return Some(format!("it ends in the middle of line {}", n + 1));
        };
        push(code, value.trim_end_matches('\r').to_owned());
        if code == 0 && value.trim() == "EOF" {
            return None;
        }
    }
    None
}
fn binary(mut b: &[u8], push: &mut dyn FnMut(i32, String)) -> Option<String> {
    // Files before release 13 use one byte for the group code.
    let wide = b.get(1) == Some(&0);
    fn take<'a>(b: &mut &'a [u8], n: usize) -> Option<&'a [u8]> {
        let r = b.get(..n)?;
        *b = &b[n..];
        Some(r)
    }
    fn int(b: &[u8]) -> i64 {
        let sign = if b.last().is_some_and(|v| v & 0x80 != 0) { 0xFF } else { 0 };
        let mut a = [sign; 8];
        a[..b.len()].copy_from_slice(b);
        i64::from_le_bytes(a)
    }
    let mut next = || -> Option<(i32, String)> {
        let code = if wide {
            int(take(&mut b, 2)?) as i32
        } else {
            match take(&mut b, 1)?[0] {
                255 => int(take(&mut b, 2)?) as i32,
                c => c as i32,
            }
        };
        let v = match code {
            10..=59 | 110..=149 | 210..=239 | 460..=469 | 1010..=1059 => f64::from_le_bytes(take(&mut b, 8)?.try_into().ok()?).to_string(),
            60..=79 | 170..=179 | 270..=289 | 370..=389 | 400..=409 | 1060..=1070 => int(take(&mut b, 2)?).to_string(),
            90..=99 | 420..=429 | 440..=459 | 1071 => int(take(&mut b, 4)?).to_string(),
            160..=169 => int(take(&mut b, 8)?).to_string(),
            290..=299 => take(&mut b, 1)?[0].to_string(),
            310..=319 | 1004 => {
                let n = take(&mut b, 1)?[0] as usize;
                take(&mut b, n)?;
                String::new()
            }
            _ => {
                let n = b.iter().position(|c| *c == 0)?;

                decode_text(take(&mut b, n + 1)?.strip_suffix(&[0])?)
            }
        };
        Some((code, v))
    };
    loop {
        match next() {
            None => return Some("the binary data ends early".into()),
            Some((code, v)) => {
                let end = code == 0 && v == "EOF";
                push(code, v);
                if end {
                    return None;
                }
            }
        }
    }
}
