//! Variable text: `{serial:04}`, `{date+30:%d/%m/%Y}`, `{csv:Name}` and friends.
//!
//! | Expression | Meaning |
//! |---|---|
//! | `{serial}` `{serial+10}` | serial number, optionally shifted |
//! | `{serial:04}` `{serial:x}` `{serial:04X}` | zero padding, hexadecimal |
//! | `{date}` `{date+30:%Y-%m-%d}` | date, shifted by days, `strftime` pattern |
//! | `{time}` `{time:%H:%M}` | time of day |
//! | `{csv:Header}` `{csv:#2}` `{csv+1:Header}` | column by name or 1-based index, optionally a later row |
//! | `{{` `}}` | literal braces |
use chrono::{DateTime, Days, NaiveDate, NaiveDateTime};
use std::fmt::Write;
use taglio_document::resolve::VariableContext;
use taglio_document::{CsvTable, VariableSources};

#[derive(Debug, Clone, PartialEq, thiserror::Error)]
pub enum VariableError {
    #[error("the '{{' at position {0} is never closed; write '{{{{' for a literal brace")]
    Unclosed(usize),
    #[error("unexpected '}}' at position {0}; write '}}}}' for a literal brace")]
    StrayBrace(usize),
    #[error("unknown field '{{{0}}}'; use serial, date, time or csv, or '{{{{' for a literal brace")]
    UnknownField(String),
    #[error("'{{{field}}}': {reason}")]
    BadFormat { field: String, reason: String },
    #[error("serial number {value} is past the end of the range ({end})")]
    SerialExhausted { value: i64, end: i64 },
    #[error("the serial number is too large to be calculated")]
    Overflow,
    #[error("no CSV file is loaded, but the text uses a CSV column")]
    NoCsv,
    #[error("the CSV file has no column '{name}' (available: {available})")]
    MissingColumn { name: String, available: String },
    #[error("the CSV file has {count} columns named '{name}'; use the column number, such as {{csv:#1}}")]
    DuplicateHeader { name: String, count: usize },
    #[error("CSV row {row} does not exist; the file has {rows} row(s)")]
    RowOutOfRange { row: i64, rows: usize },
    #[error("the date and time '{0}' is not valid ISO 8601")]
    BadClock(String),
    #[error("cannot read the CSV file: {0}")]
    BadCsv(String),
}
type Result<T> = std::result::Result<T, VariableError>;

/// What a text depends on.
#[derive(Debug, Clone, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum Field {
    Serial,
    Date,
    Time,
    /// Column name, or `#n`.
    Csv(String),
}
#[derive(Debug, Clone, PartialEq)]
pub(crate) enum Part {
    Lit(String),
    Serial { add: i64, width: usize, zero: bool, hex: Option<bool> },
    Clock { date: bool, days: i64, format: String },
    Csv { column: String, rows: i64 },
}

fn field(src: &str) -> Result<Part> {
    let bad = |reason: String| VariableError::BadFormat { field: src.into(), reason };
    let (head, format) = src.split_once(':').map_or((src, None), |(a, b)| (a, Some(b)));
    let split = head.find(['+', '-']).unwrap_or(head.len());
    let (name, shift) = (head[..split].trim(), head[split..].trim());
    let shift = if shift.is_empty() { 0 } else { shift.parse::<i64>().map_err(|_| bad(format!("'{shift}' is not a whole number")))? };
    match name {
        "serial" => {
            let f = format.unwrap_or("");
            let digits = f.trim_end_matches(['x', 'X']);
            let hex = match &f[digits.len()..] {
                "" => None,
                "x" => Some(false),
                "X" => Some(true),
                _ => return Err(bad("use x or X once for hexadecimal".into())),
            };
            let width = if digits.is_empty() {
                0
            } else {
                digits
                    .parse::<usize>()
                    .ok()
                    .filter(|w| *w <= 64)
                    .ok_or_else(|| bad(format!("'{digits}' is not a width between 0 and 64")))?
            };
            Ok(Part::Serial { add: shift, width, zero: digits.starts_with('0'), hex })
        }
        "date" | "time" => {
            let date = name == "date";
            if !date && shift != 0 {
                return Err(bad("only dates can be shifted".into()));
            }
            let format = format.filter(|f| !f.is_empty()).unwrap_or(if date { "%Y-%m-%d" } else { "%H:%M:%S" });
            if chrono::format::StrftimeItems::new(format).any(|i| matches!(i, chrono::format::Item::Error)) {
                return Err(bad(format!("'{format}' is not a valid date pattern")));
            }
            Ok(Part::Clock { date, days: shift, format: format.into() })
        }
        "csv" => match format.map(str::trim) {
            None | Some("") => Err(bad("name a column, for example {csv:Name} or {csv:#1}".into())),
            Some(c) => Ok(Part::Csv { column: c.into(), rows: shift }),
        },
        _ => Err(VariableError::UnknownField(src.into())),
    }
}
pub(crate) fn parse(text: &str) -> Result<Vec<Part>> {
    let (mut out, mut lit) = (vec![], String::new());
    let mut rest = text;
    while let Some(i) = rest.find(['{', '}']) {
        lit.push_str(&rest[..i]);
        let at = text[..text.len() - rest.len() + i].chars().count() + 1;
        let tail = &rest[i..];
        if tail.starts_with("{{") || tail.starts_with("}}") {
            lit.push_str(&tail[..1]);
            rest = &tail[2..];
        } else if tail.starts_with('}') {
            return Err(VariableError::StrayBrace(at));
        } else {
            let end = tail.find('}').ok_or(VariableError::Unclosed(at))?;
            if !lit.is_empty() {
                out.push(Part::Lit(std::mem::take(&mut lit)));
            }
            out.push(field(&tail[1..end])?);
            rest = &tail[end + 1..];
        }
    }
    lit.push_str(rest);
    if !lit.is_empty() {
        out.push(Part::Lit(lit));
    }
    Ok(out)
}
fn clock(now: &str) -> Result<NaiveDateTime> {
    let now = now.trim();
    if let Ok(d) = DateTime::parse_from_rfc3339(now) {
        return Ok(d.naive_local());
    }
    ["%Y-%m-%dT%H:%M:%S%.f", "%Y-%m-%d %H:%M:%S%.f", "%Y-%m-%dT%H:%M", "%Y-%m-%d %H:%M"]
        .iter()
        .find_map(|f| NaiveDateTime::parse_from_str(now, f).ok())
        .or_else(|| NaiveDate::parse_from_str(now, "%Y-%m-%d").ok()?.and_hms_opt(0, 0, 0))
        .ok_or_else(|| VariableError::BadClock(now.into()))
}
fn serial(ctx: &VariableContext, shape_offset: i64) -> Result<i64> {
    let s = &ctx.sources;
    let value = ctx
        .offset
        .checked_add(shape_offset)
        .and_then(|o| o.checked_mul(s.increment))
        .and_then(|o| o.checked_add(s.current))
        .ok_or(VariableError::Overflow)?;
    match s.end {
        // A countdown ends at the bottom of its range.
        Some(end) if (s.increment >= 0 && value > end) || (s.increment < 0 && value < end) => {
            Err(VariableError::SerialExhausted { value, end })
        }
        _ => Ok(value),
    }
}
fn csv_row(ctx: &VariableContext, shape_offset: i64) -> Result<i64> {
    let s = &ctx.sources;
    let moved = s.current.checked_sub(s.start).ok_or(VariableError::Overflow)?;
    // Without an increment the serial never moves, so only the offsets select the row.
    let base = if s.increment == 0 { 0 } else { moved.checked_div(s.increment).ok_or(VariableError::Overflow)? };
    base.checked_add(ctx.offset).and_then(|r| r.checked_add(shape_offset)).ok_or(VariableError::Overflow)
}
fn csv_column(t: &CsvTable, column: &str) -> Result<usize> {
    let width = t.rows.iter().map(Vec::len).max().unwrap_or(0).max(t.header.len());
    let missing = || {
        let available = if t.header.is_empty() { format!("#1 to #{width}, the file has no header") } else { t.header.join(", ") };
        VariableError::MissingColumn { name: column.into(), available }
    };
    if let Some(n) = column.strip_prefix('#').and_then(|n| n.trim().parse::<usize>().ok()) {
        return if (1..=width).contains(&n) { Ok(n - 1) } else { Err(missing()) };
    }
    let hits: Vec<usize> = t.header.iter().enumerate().filter(|(_, h)| h.trim() == column).map(|(i, _)| i).collect();
    match hits[..] {
        [] => Err(missing()),
        [i] => Ok(i),
        _ => Err(VariableError::DuplicateHeader { name: column.into(), count: hits.len() }),
    }
}
/// Replace every expression in `text`.
pub fn resolve(text: &str, ctx: &VariableContext, shape_offset: i64) -> Result<String> {
    let mut out = String::with_capacity(text.len());
    for p in parse(text)? {
        match p {
            Part::Lit(s) => out.push_str(&s),
            Part::Serial { add, width, zero, hex } => {
                let v = serial(ctx, shape_offset)?.checked_add(add).ok_or(VariableError::Overflow)?;
                let sign = if v < 0 { "-" } else { "" };
                let digits = match hex {
                    None => v.unsigned_abs().to_string(),
                    Some(false) => format!("{:x}", v.unsigned_abs()),
                    Some(true) => format!("{:X}", v.unsigned_abs()),
                };
                let fill = width.saturating_sub(sign.len() + digits.len());
                let pad = if zero { "0" } else { " " }.repeat(fill);
                out.push_str(&if zero { format!("{sign}{pad}{digits}") } else { format!("{pad}{sign}{digits}") });
            }
            Part::Clock { date, days, format } => {
                let bad =
                    |reason: &str| VariableError::BadFormat { field: if date { "date" } else { "time" }.into(), reason: reason.into() };
                let now = clock(&ctx.now)?;
                let step = Days::new(days.unsigned_abs());
                let t = if days < 0 { now.checked_sub_days(step) } else { now.checked_add_days(step) }
                    .ok_or_else(|| bad("the date is out of range"))?;
                write!(out, "{}", t.format(&format)).map_err(|_| bad("the pattern needs a time zone, which is not available"))?;
            }
            Part::Csv { column, rows } => {
                let t = ctx.sources.csv.as_ref().ok_or(VariableError::NoCsv)?;
                let col = csv_column(t, &column)?;
                let row = csv_row(ctx, shape_offset)?.checked_add(rows).ok_or(VariableError::Overflow)?;
                let cells = usize::try_from(row).ok().and_then(|r| t.rows.get(r));
                let cells = cells.ok_or(VariableError::RowOutOfRange { row: row.saturating_add(1), rows: t.rows.len() })?;
                let cell = cells.get(col).ok_or_else(|| VariableError::MissingColumn {
                    name: column,
                    available: format!("this row has only {} column(s)", cells.len()),
                })?;
                out.push_str(cell);
            }
        }
    }
    Ok(out)
}
/// Fields used by a text, sorted and without repetitions.
pub fn fields_used(text: &str) -> Result<Vec<Field>> {
    let mut f: Vec<Field> = parse(text)?
        .into_iter()
        .filter_map(|p| match p {
            Part::Lit(_) => None,
            Part::Serial { .. } => Some(Field::Serial),
            Part::Clock { date, .. } => Some(if date { Field::Date } else { Field::Time }),
            Part::Csv { column, .. } => Some(Field::Csv(column)),
        })
        .collect();
    f.sort();
    f.dedup();
    Ok(f)
}
/// The next `count` instances: one row per instance, one cell per `(text, shape offset)`.
pub fn preview(project_vars: &VariableContext, texts: &[(&str, i64)], count: usize) -> Vec<Vec<Result<String>>> {
    (0..count)
        .map(|i| {
            let ctx = VariableContext {
                offset: project_vars.offset.saturating_add(i64::try_from(i).unwrap_or(i64::MAX)),
                ..project_vars.clone()
            };
            texts.iter().map(|(t, o)| resolve(t, &ctx, *o)).collect()
        })
        .collect()
}
/// Sources for the job after `instances_completed` instances. Call it only once the job has
/// succeeded; whether to do so (`auto_advance`) is up to the caller.
pub fn advance(s: &VariableSources, instances_completed: u32) -> VariableSources {
    VariableSources { current: s.current.saturating_add(s.increment.saturating_mul(instances_completed.into())), ..s.clone() }
}

fn decode(bytes: &[u8]) -> Result<String> {
    let bad = |s: &str| VariableError::BadCsv(s.into());
    if let Some(b) = bytes.strip_prefix(b"\xEF\xBB\xBF") {
        return String::from_utf8(b.to_vec()).map_err(|_| bad("it is marked as UTF-8 but contains invalid characters"));
    }
    if bytes.starts_with(b"\xFF\xFE") || bytes.starts_with(b"\xFE\xFF") {
        return Err(bad("UTF-16 is not supported; save it as UTF-8"));
    }
    if let Ok(s) = std::str::from_utf8(bytes) {
        return Ok(s.into());
    }
    // Windows-1252 differs from Latin-1 only in 0x80..=0x9F.
    const HIGH: [char; 32] = [
        '€', '\0', '‚', 'ƒ', '„', '…', '†', '‡', 'ˆ', '‰', 'Š', '‹', 'Œ', '\0', 'Ž', '\0', '\0', '‘', '’', '“', '”', '•', '–', '—', '˜',
        '™', 'š', '›', 'œ', '\0', 'ž', 'Ÿ',
    ];
    bytes
        .iter()
        .map(|&b| match b {
            0x80..=0x9F => Some(HIGH[usize::from(b) - 0x80]).filter(|c| *c != '\0'),
            _ => Some(char::from(b)),
        })
        .collect::<Option<String>>()
        .ok_or_else(|| bad("the text is neither UTF-8 nor Windows-1252"))
}
/// The candidate that splits the first records most consistently; a comma when none occurs.
fn detect_delimiter(text: &str) -> u8 {
    let score = |d: u8| {
        let mut r = csv::ReaderBuilder::new().has_headers(false).flexible(true).delimiter(d).from_reader(text.as_bytes());
        let n: Vec<usize> = r.records().take(20).map_while(|r| r.ok()).map(|r| r.len()).collect();
        let first = n.first().copied().unwrap_or(0);
        let same = n.iter().filter(|x| **x == first).count();
        if first < 2 { (0, 0) } else { (same * 1000 / n.len(), first) }
    };
    let mut best = (b',', score(b','));
    for d in *b";\t|" {
        let s = score(d);
        if s > best.1 {
            best = (d, s);
        }
    }
    best.0
}
/// Read a CSV file in UTF-8 or Windows-1252. `delimiter: None` detects comma, semicolon, tab or bar.
pub fn load_csv(name: &str, bytes: &[u8], has_header: bool, delimiter: Option<u8>) -> Result<CsvTable> {
    let text = decode(bytes)?;
    let delimiter = delimiter.unwrap_or_else(|| detect_delimiter(&text));
    let mut r = csv::ReaderBuilder::new().has_headers(false).delimiter(delimiter).from_reader(text.as_bytes());
    let mut rows = vec![];
    for rec in r.records() {
        let rec = rec.map_err(|e| {
            VariableError::BadCsv(match e.kind() {
                csv::ErrorKind::UnequalLengths { pos, expected_len, len } => {
                    format!("line {} has {len} column(s) instead of {expected_len}", pos.as_ref().map_or(0, |p| p.line()))
                }
                _ => e.to_string(),
            })
        })?;
        rows.push(rec.iter().map(String::from).collect::<Vec<_>>());
    }
    if rows.is_empty() {
        return Err(VariableError::BadCsv("it is empty".into()));
    }
    let header = if has_header { rows.remove(0).iter().map(|h| h.trim().to_string()).collect() } else { vec![] };
    Ok(CsvTable { name: name.into(), header, rows })
}

#[cfg(test)]
mod tests {
    use super::*;
    use proptest::prelude::*;
    fn ctx() -> VariableContext {
        let csv = load_csv("t", b"Name,Qty,Name\nAda,1,x\nBob,2,y\nCy,3,z\n", true, None).unwrap();
        let sources = VariableSources { start: 10, current: 12, end: Some(20), increment: 2, auto_advance: false, csv: Some(csv) };
        VariableContext { sources, offset: 0, now: "2024-02-28T09:05:07".into() }
    }
    fn ok(t: &str) -> String {
        resolve(t, &ctx(), 0).unwrap()
    }
    #[test]
    fn expressions() {
        for (t, want) in [
            ("plain", "plain"),
            ("", ""),
            ("N{serial}", "N12"),
            ("{serial:04}|{serial:5}|{serial:x}|{serial:04X}", "0012|   12|c|000C"),
            ("{serial+10} {serial-13:04}", "22 -001"),
            ("{date} {time}", "2024-02-28 09:05:07"),
            ("{date+2:%d.%m.%y} {date-59:%Y} {time:%H:%M}", "01.03.24 2023 09:05"),
            ("{csv:Qty} {csv:#1} {csv+1:#1}", "2 Bob Cy"),
            ("{{serial}} }}{{", "{serial} }{"),
            ("è{serial}€", "è12€"),
        ] {
            assert_eq!(ok(t), want, "{t}");
        }
    }
    #[test]
    fn offsets_and_limits() {
        let mut c = ctx();
        c.offset = 1;
        assert_eq!(resolve("{serial} {csv:#1}", &c, 0).unwrap(), "14 Cy");
        assert_eq!(resolve("{serial}", &c, 3).unwrap(), "20");
        assert_eq!(resolve("{serial}", &c, 4), Err(VariableError::SerialExhausted { value: 22, end: 20 }));
        assert_eq!(resolve("{csv:#1}", &c, 1), Err(VariableError::RowOutOfRange { row: 4, rows: 3 }));
        assert_eq!(resolve("{csv:#1}", &c, -5), Err(VariableError::RowOutOfRange { row: -2, rows: 3 }));
        assert_eq!(resolve("{serial}", &c, i64::MAX), Err(VariableError::Overflow));
        c.sources = VariableSources { start: 5, current: 2, end: Some(1), increment: -1, ..c.sources };
        assert_eq!(resolve("{serial}", &c, 0).unwrap(), "1");
        assert!(matches!(resolve("{serial}", &c, 1), Err(VariableError::SerialExhausted { value: 0, .. })));
        c.sources.increment = 0;
        assert_eq!(resolve("{csv:#1}", &c, 0).unwrap(), "Bob");
    }
    #[test]
    fn errors() {
        let e = |t: &str| resolve(t, &ctx(), 0).unwrap_err();
        assert_eq!(e("ab{serial"), VariableError::Unclosed(3));
        assert_eq!(e("à}"), VariableError::StrayBrace(2));
        assert_eq!(e("{foo}"), VariableError::UnknownField("foo".into()));
        assert!(e("{foo}").to_string().contains("'{foo}'"), "{}", e("{foo}"));
        assert!(matches!(e("{csv:Name}"), VariableError::DuplicateHeader { count: 2, .. }));
        assert!(matches!(e("{csv:Nope}"), VariableError::MissingColumn { .. }));
        assert!(matches!(e("{csv:#4}"), VariableError::MissingColumn { .. }));
        assert!(matches!(e("{csv:#0}"), VariableError::MissingColumn { .. }));
        for t in ["{serial:zz}", "{serial:xx}", "{serial:99}", "{serial+a}", "{csv}", "{csv:}", "{date:%Q}", "{date:%z}", "{time+1}"] {
            assert!(matches!(e(t), VariableError::BadFormat { .. }), "{t} {:?}", e(t));
        }
        let none = VariableContext::default();
        assert_eq!(resolve("{csv:#1}", &none, 0), Err(VariableError::NoCsv));
        assert!(matches!(resolve("{date}", &none, 0), Err(VariableError::BadClock(_))));
    }
    #[test]
    fn clocks() {
        for n in ["2024-02-28T09:05:07+02:00", "2024-02-28 09:05:07.25", "2024-02-28T09:05"] {
            let c = VariableContext { now: n.into(), ..Default::default() };
            assert_eq!(resolve("{date} {time:%H:%M}", &c, 0).unwrap(), "2024-02-28 09:05");
        }
    }
    #[test]
    fn csv_loading() {
        let t = load_csv("a", "\u{feff}Città;Nr\n\"Forlì; centro\";1\n".as_bytes(), true, None).unwrap();
        assert_eq!((t.header, t.rows), (vec!["Città".into(), "Nr".into()], vec![vec!["Forlì; centro".to_string(), "1".into()]]));
        let t = load_csv("a", b"Caff\xe8\t5 \x80\n", false, None).unwrap();
        assert_eq!((t.header.len(), &t.rows[0][..]), (0, &["Caffè".to_string(), "5 €".into()][..]));
        assert_eq!(load_csv("a", b"one\ntwo\n", false, None).unwrap().rows.len(), 2);
        assert_eq!(load_csv("a", b"a|b,c\nd|e\n", false, None).unwrap().rows[1], ["d", "e"]);
        assert_eq!(load_csv("a", b"1;5,0\n2;6,5\n", false, Some(b';')).unwrap().rows[1], ["2", "6,5"]);
        for bad in [&b""[..], b"a,b\n1\n", b"\xff\xfea\0", b"\x81\xff"] {
            assert!(matches!(load_csv("a", bad, false, None), Err(VariableError::BadCsv(_))), "{bad:?}");
        }
        assert!(load_csv("a", b"a,b\n1,2\n3\n", true, None).unwrap_err().to_string().contains("line 3"));
    }
    #[test]
    fn preview_advance_and_fields() {
        let c = ctx();
        let p = preview(&c, &[("{serial}", 0), ("{csv:#1}", 1)], 3);
        assert_eq!(p[0], [Ok("12".to_string()), Ok("Cy".into())]);
        assert_eq!(p[2][0], Ok("16".into()));
        assert!(p[1][1].is_err());
        let next = advance(&c.sources, 3);
        assert_eq!((next.current, next.start), (18, 10));
        let next = VariableContext { sources: advance(&c.sources, 1), ..c };
        assert_eq!(resolve("{serial} {csv:#1}", &next, 0).unwrap(), "14 Cy");
        let f = fields_used("{serial}{serial:x} {time} {csv:A} {csv:#2}{{date}}").unwrap();
        assert_eq!(f, [Field::Serial, Field::Time, Field::Csv("#2".into()), Field::Csv("A".into())]);
        assert!(fields_used("{").is_err());
    }
    proptest! {
        #[test]
        fn never_panics(t in "[{}a-z:+#%0-9 è-]{0,20}", o in any::<i64>()) {
            let _ = resolve(&t, &ctx(), o);
        }
        #[test]
        fn escaped_text_round_trips(t in ".{0,30}") {
            let e = t.replace('{', "{{").replace('}', "}}");
            prop_assert_eq!(resolve(&e, &VariableContext::default(), 0).unwrap(), t);
        }
        #[test]
        fn advancing_equals_offsetting(n in 0u32..1000, cur in -1000i64..1000, inc in -5i64..5) {
            let s = VariableSources { current: cur, increment: inc, ..Default::default() };
            let a = VariableContext { sources: advance(&s, n), ..Default::default() };
            let b = VariableContext { sources: s, offset: n.into(), ..Default::default() };
            prop_assert_eq!(resolve("{serial}", &a, 0), resolve("{serial}", &b, 0));
        }
        #[test]
        fn csv_never_panics(b in proptest::collection::vec(any::<u8>(), 0..60)) {
            let _ = load_csv("x", &b, true, None);
        }
    }
}
