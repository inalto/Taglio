//! Translations at run time.
//!
//! # Catalog format
//! A small subset of Project Fluent, one `<locale>.ftl` file per language (`i18n/en.ftl` is the
//! reference):
//!
//! ```text
//! # status: machine-drafted, needs native review
//! ## Section title
//! action-save = Save
//! file-open-failed = Cannot open { $name }.
//! shapes-selected = { $count ->
//!     [0] Nothing selected
//!     [one] { $count } shape selected
//!    *[other] { $count } shapes selected
//! }
//! ```
//! Continuation lines are indented. `{ "{" }` writes a brace. Variant names are CLDR plural
//! categories (`zero one two few many other`), exact numbers or, for text arguments, plain words.
//! The variant marked with `*` is used when nothing else fits. Header comments: `status`, and for
//! languages Taglio does not know `name`, `direction: rtl` and `plural: <known locale>`.
use crate::{LibraryError, Result};
use std::borrow::Cow;
use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;
use std::sync::LazyLock;

// ---------------------------------------------------------------- locales

/// CLDR cardinal rules, grouped by the languages that share them.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PluralRule {
    /// ja, ko, zh, vi, id, th
    None,
    /// en, de, nl, sv, fi: one for exactly 1 without decimals.
    OneInteger,
    /// da, nb, hu, tr, el, bg: one for 1.
    One,
    /// it, es: one, and many for whole millions.
    OneMany,
    /// fr, pt-BR: one for 0 to below 2, many for whole millions.
    ZeroOneMany,
    Polish,
    /// cs, sk
    Czech,
    Romanian,
    /// ru, uk
    Russian,
    Arabic,
    Hebrew,
    Slovenian,
    Croatian,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Category {
    Zero,
    One,
    Two,
    Few,
    Many,
    Other,
}
impl Category {
    pub const fn name(self) -> &'static str {
        match self {
            Self::Zero => "zero",
            Self::One => "one",
            Self::Two => "two",
            Self::Few => "few",
            Self::Many => "many",
            Self::Other => "other",
        }
    }
}
impl PluralRule {
    /// `decimals` is the number of digits shown after the separator: "1" and "1.0" can differ.
    pub fn category(self, value: f64, decimals: usize) -> Category {
        use Category::*;
        if !value.is_finite() {
            return Other;
        }
        // CLDR operands: i = integer part, f = shown fraction digits as a number, v = their count.
        let text = format!("{:.*}", decimals, value.abs());
        let (i, f) = text.split_once('.').unwrap_or((&text, ""));
        let v = f.len();
        // Only the last digits and small values matter to the rules.
        let last = |s: &str, n: usize| s[s.len().saturating_sub(n)..].parse::<u32>().unwrap_or(0);
        let small = i.parse::<u32>().unwrap_or(u32::MAX);
        let (i10, i100, f10, f100) = (last(i, 1), last(i, 2), last(f, 1), last(f, 2));
        let whole = f.bytes().all(|b| b == b'0');
        let is = |n: u32| whole && small == n;
        let million = v == 0 && small != 0 && i.len() > 6 && i.ends_with("000000");
        match self {
            Self::None => Other,
            Self::OneInteger if small == 1 && v == 0 => One,
            Self::One if is(1) => One,
            Self::OneMany if is(1) => One,
            Self::ZeroOneMany if small < 2 => One,
            Self::OneMany | Self::ZeroOneMany if million => Many,
            Self::Polish if v > 0 => Other,
            Self::Polish if small == 1 => One,
            Self::Polish if (2..=4).contains(&i10) && !(12..=14).contains(&i100) => Few,
            Self::Polish => Many,
            Self::Czech if v > 0 => Many,
            Self::Czech if small == 1 => One,
            Self::Czech if (2..=4).contains(&small) => Few,
            Self::Romanian if small == 1 && v == 0 => One,
            Self::Romanian if v > 0 || small == 0 || (1..=19).contains(&i100) => Few,
            Self::Russian if v > 0 => Other,
            Self::Russian if i10 == 1 && i100 != 11 => One,
            Self::Russian if (2..=4).contains(&i10) && !(12..=14).contains(&i100) => Few,
            Self::Russian => Many,
            Self::Arabic if is(0) => Zero,
            Self::Arabic if is(1) => One,
            Self::Arabic if is(2) => Two,
            Self::Arabic if whole && (3..=10).contains(&i100) => Few,
            Self::Arabic if whole && i100 >= 11 => Many,
            Self::Hebrew if (small == 1 && v == 0) || (small == 0 && v > 0) => One,
            Self::Hebrew if small == 2 && v == 0 => Two,
            Self::Slovenian if v > 0 => Few,
            Self::Slovenian if i100 == 1 => One,
            Self::Slovenian if i100 == 2 => Two,
            Self::Slovenian if (3..=4).contains(&i100) => Few,
            Self::Croatian if (v == 0 && i10 == 1 && i100 != 11) || (f10 == 1 && f100 != 11) => One,
            Self::Croatian
                if (v == 0 && (2..=4).contains(&i10) && !(12..=14).contains(&i100))
                    || ((2..=4).contains(&f10) && !(12..=14).contains(&f100)) =>
            {
                Few
            }
            _ => Other,
        }
    }
}
#[derive(Debug, Clone, PartialEq)]
pub struct Locale {
    /// BCP 47, for example `pt-BR`.
    pub code: String,
    /// In the language itself.
    pub name: String,
    pub rtl: bool,
    pub plural: PluralRule,
    pub decimal: char,
    pub group: char,
    /// Digits before the first group separator is used: 4 for `1.234`, 5 for `12 345`.
    pub group_from: usize,
    /// `chrono` pattern of a numeric date.
    pub date: String,
}
/// The languages Taglio ships files for, English and Italian first.
pub fn locales() -> &'static [Locale] {
    static L: LazyLock<Vec<Locale>> = LazyLock::new(|| {
        use PluralRule as P;
        const NB: char = '\u{a0}';
        let l = |code: &str, name: &str, plural, decimal, group, group_from, date: &str| Locale {
            code: code.into(),
            name: name.into(),
            rtl: matches!(code, "ar" | "he"),
            plural,
            decimal,
            group,
            group_from,
            date: date.into(),
        };
        vec![
            l("en", "English", P::OneInteger, '.', ',', 4, "%-d %b %Y"),
            l("it", "Italiano", P::OneMany, ',', '.', 4, "%d/%m/%Y"),
            l("de", "Deutsch", P::OneInteger, ',', '.', 4, "%d.%m.%Y"),
            l("fr", "Français", P::ZeroOneMany, ',', '\u{202f}', 4, "%d/%m/%Y"),
            l("es", "Español", P::OneMany, ',', '.', 5, "%d/%m/%Y"),
            l("pt-BR", "Português (Brasil)", P::ZeroOneMany, ',', '.', 4, "%d/%m/%Y"),
            l("nl", "Nederlands", P::OneInteger, ',', '.', 4, "%d-%m-%Y"),
            l("pl", "Polski", P::Polish, ',', NB, 5, "%d.%m.%Y"),
            l("cs", "Čeština", P::Czech, ',', NB, 4, "%-d. %-m. %Y"),
            l("sv", "Svenska", P::OneInteger, ',', NB, 4, "%Y-%m-%d"),
            l("da", "Dansk", P::One, ',', '.', 4, "%d.%m.%Y"),
            l("nb", "Norsk bokmål", P::One, ',', NB, 4, "%d.%m.%Y"),
            l("fi", "Suomi", P::OneInteger, ',', NB, 4, "%-d.%-m.%Y"),
            l("hu", "Magyar", P::One, ',', NB, 5, "%Y. %m. %d."),
            l("ro", "Română", P::Romanian, ',', '.', 4, "%d.%m.%Y"),
            l("tr", "Türkçe", P::One, ',', '.', 4, "%d.%m.%Y"),
            l("el", "Ελληνικά", P::One, ',', '.', 4, "%-d/%-m/%Y"),
            l("ru", "Русский", P::Russian, ',', NB, 4, "%d.%m.%Y"),
            l("uk", "Українська", P::Russian, ',', NB, 4, "%d.%m.%Y"),
            l("bg", "Български", P::One, ',', NB, 5, "%-d.%m.%Y г."),
            l("ja", "日本語", P::None, '.', ',', 4, "%Y/%m/%d"),
            l("ko", "한국어", P::None, '.', ',', 4, "%Y. %-m. %-d."),
            l("zh-CN", "简体中文", P::None, '.', ',', 4, "%Y/%-m/%-d"),
            l("zh-TW", "繁體中文", P::None, '.', ',', 4, "%Y/%-m/%-d"),
            l("ar", "العربية", P::Arabic, '.', ',', 4, "%-d/%-m/%Y"),
            l("he", "עברית", P::Hebrew, '.', ',', 4, "%-d.%-m.%Y"),
            l("vi", "Tiếng Việt", P::None, ',', '.', 4, "%d/%m/%Y"),
            l("id", "Bahasa Indonesia", P::None, ',', '.', 4, "%d/%m/%Y"),
            l("th", "ไทย", P::None, '.', ',', 4, "%-d/%-m/%Y"),
            l("sk", "Slovenčina", P::Czech, ',', NB, 4, "%-d. %-m. %Y"),
            l("sl", "Slovenščina", P::Slovenian, ',', '.', 4, "%-d. %-m. %Y"),
            l("hr", "Hrvatski", P::Croatian, ',', '.', 4, "%d. %m. %Y."),
        ]
    });
    &L
}
macro_rules! embedded { ($($c:literal),*) => { &[$(($c, include_str!(concat!("../i18n/", $c, ".ftl")))),*] } }
const EMBEDDED: &[(&str, &str)] = embedded!(
    "en", "it", "de", "fr", "es", "pt-BR", "nl", "pl", "cs", "sv", "da", "nb", "fi", "hu", "ro", "tr", "el", "ru", "uk", "bg", "ja", "ko",
    "zh-CN", "zh-TW", "ar", "he", "vi", "id", "th", "sk", "sl", "hr"
);

// ---------------------------------------------------------------- catalogs

#[derive(Debug, Clone, PartialEq)]
enum Part {
    Text(String),
    Var(String),
    Select { var: String, variants: Vec<(String, Vec<Part>)>, default: usize },
}
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SyntaxError {
    /// Counted from 1.
    pub line: usize,
    pub message: String,
}
#[derive(Debug, Clone, PartialEq, Default)]
pub struct Catalog {
    /// `status`, `name`, `direction`, `plural` from the header comments.
    pub header: BTreeMap<String, String>,
    messages: BTreeMap<String, Vec<Part>>,
    /// Messages with errors are left out; the others work.
    pub errors: Vec<SyntaxError>,
}
impl Catalog {
    pub fn parse(text: &str) -> Self {
        let mut c = Self::default();
        let lines: Vec<&str> = text.trim_start_matches('\u{feff}').lines().collect();
        let indented = |l: &str| l.starts_with([' ', '\t', '}']);
        let mut n = 0;
        while n < lines.len() {
            let (line, at) = (lines[n], n + 1);
            n += 1;
            if line.trim().is_empty() {
                continue;
            }
            if let Some(comment) = line.strip_prefix('#') {
                let field = comment.split_once(':').map(|(k, v)| (k.trim(), v.trim()));
                if let Some((k @ ("status" | "name" | "direction" | "plural"), v)) = field
                    && c.messages.is_empty()
                {
                    c.header.entry(k.into()).or_insert_with(|| v.into());
                }
                continue;
            }
            let mut body = vec![];
            while n < lines.len() && (indented(lines[n]) || lines[n].trim().is_empty()) {
                body.push(lines[n].trim());
                n += 1;
            }
            let mut fail = |message: String| c.errors.push(SyntaxError { line: at, message });
            let Some((key, first)) = line.split_once('=') else {
                fail("expected 'key = text'".into());
                continue;
            };
            let key = key.trim_end();
            if key.is_empty() || !key.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_') {
                fail(format!("'{key}' is not a valid key"));
                continue;
            }
            let raw = std::iter::once(first.trim()).chain(body).collect::<Vec<_>>().join("\n");
            let raw: Vec<char> = raw.trim().chars().collect();
            match (Parser { s: &raw, pos: 0 }).message() {
                Err(e) => fail(format!("{key}: {e}")),
                Ok(_) if c.messages.contains_key(key) => fail(format!("{key} occurs twice")),
                Ok(p) => drop(c.messages.insert(key.into(), p)),
            }
        }
        c
    }
    pub fn keys(&self) -> impl Iterator<Item = &str> {
        self.messages.keys().map(String::as_str)
    }
    /// Names of the arguments a message uses.
    pub fn placeholders(&self, key: &str) -> BTreeSet<&str> {
        fn go<'a>(p: &'a [Part], out: &mut BTreeSet<&'a str>) {
            for p in p {
                match p {
                    Part::Text(_) => {}
                    Part::Var(v) => drop(out.insert(v)),
                    Part::Select { var, variants, .. } => {
                        out.insert(var);
                        variants.iter().for_each(|v| go(&v.1, out));
                    }
                }
            }
        }
        let mut out = BTreeSet::new();
        go(self.messages.get(key).map_or(&[], |v| v), &mut out);
        out
    }
    /// Set only by a person who checked the file: `# status: reviewed`.
    pub fn is_reviewed(&self) -> bool {
        self.header.get("status").is_some_and(|s| s == "reviewed")
    }
}
struct Parser<'a> {
    s: &'a [char],
    pos: usize,
}
impl Parser<'_> {
    fn peek(&self) -> Option<char> {
        self.s.get(self.pos).copied()
    }
    fn skip_space(&mut self) {
        while self.peek().is_some_and(char::is_whitespace) {
            self.pos += 1;
        }
    }
    fn eat(&mut self, c: char) -> std::result::Result<(), String> {
        if self.peek() == Some(c) {
            self.pos += 1;
            return Ok(());
        }
        Err(match self.peek() {
            Some(x) => format!("expected '{c}' but found '{x}'"),
            None => format!("expected '{c}' but the text ends"),
        })
    }
    fn word(&mut self) -> std::result::Result<String, String> {
        let start = self.pos;
        while self.peek().is_some_and(|c| c.is_ascii_alphanumeric() || "-_.".contains(c)) {
            self.pos += 1;
        }
        if start == self.pos { Err("a name is missing".into()) } else { Ok(self.s[start..self.pos].iter().collect()) }
    }
    fn message(mut self) -> std::result::Result<Vec<Part>, String> {
        let p = self.pattern(0)?;
        match self.peek() {
            Some(_) => Err("there is a '}' too many".into()),
            None if p.is_empty() => Err("the text is empty".into()),
            None => Ok(p),
        }
    }
    /// Stops at the end, before a closing brace and, inside a selection, before the next variant.
    fn pattern(&mut self, depth: usize) -> std::result::Result<Vec<Part>, String> {
        let (mut out, mut text) = (vec![], String::new());
        while let Some(c) = self.peek() {
            match c {
                '}' => break,
                '{' => {
                    self.pos += 1;
                    if !text.is_empty() {
                        out.push(Part::Text(std::mem::take(&mut text)));
                    }
                    let p = self.placeable(depth)?;
                    out.push(p);
                }
                '\n' if depth > 0 => {
                    let back = self.pos;
                    self.skip_space();
                    if self.peek().is_none_or(|c| "}[*".contains(c)) {
                        break;
                    }
                    self.pos = back + 1;
                    text.push('\n');
                }
                _ => {
                    text.push(c);
                    self.pos += 1;
                }
            }
        }
        if !text.is_empty() {
            out.push(Part::Text(text));
        }
        if depth > 0 {
            if let Some(Part::Text(t)) = out.first_mut() {
                *t = t.trim_start().into();
            }
            if let Some(Part::Text(t)) = out.last_mut() {
                *t = t.trim_end().into();
            }
            out.retain(|p| !matches!(p, Part::Text(t) if t.is_empty()));
        }
        Ok(out)
    }
    fn placeable(&mut self, depth: usize) -> std::result::Result<Part, String> {
        if depth > 3 {
            return Err("selections are nested too deeply".into());
        }
        self.skip_space();
        if self.peek() == Some('"') {
            self.pos += 1;
            let start = self.pos;
            while self.peek().is_some_and(|c| c != '"') {
                self.pos += 1;
            }
            let t = self.s[start..self.pos].iter().collect();
            self.eat('"')?;
            self.skip_space();
            self.eat('}')?;
            return Ok(Part::Text(t));
        }
        self.eat('$')?;
        let var = self.word()?;
        self.skip_space();
        if self.peek() == Some('}') {
            self.pos += 1;
            return Ok(Part::Var(var));
        }
        self.eat('-')?;
        self.eat('>')?;
        let (mut variants, mut default) = (vec![], None);
        loop {
            self.skip_space();
            match self.peek() {
                Some('}') => break,
                Some('*') => {
                    self.pos += 1;
                    if default.replace(variants.len()).is_some() {
                        return Err("only one variant can be the default".into());
                    }
                }
                _ => {}
            }
            self.eat('[')?;
            self.skip_space();
            let key = self.word()?;
            self.skip_space();
            self.eat(']')?;
            if variants.iter().any(|(k, _)| *k == key) {
                return Err(format!("the variant [{key}] occurs twice"));
            }
            let p = self.pattern(depth + 1)?;
            variants.push((key, p));
        }
        self.eat('}')?;
        let default = default.ok_or("one variant must be marked with '*' as the default")?;
        Ok(Part::Select { var, variants, default })
    }
}

// ---------------------------------------------------------------- use

/// Value for a placeholder.
#[derive(Debug, Clone, PartialEq)]
pub enum Arg {
    Text(String),
    /// A number and its decimals, written for the current language.
    Number(f64, usize),
}
impl From<&str> for Arg {
    fn from(v: &str) -> Self {
        Self::Text(v.into())
    }
}
impl From<String> for Arg {
    fn from(v: String) -> Self {
        Self::Text(v)
    }
}
macro_rules! arg_int { ($($t:ty),*) => { $(impl From<$t> for Arg { fn from(v: $t) -> Self { Self::Number(v as f64, 0) } })* } }
arg_int!(i32, i64, u32, u64, usize);

/// Problems of one language compared with English.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct CatalogReport {
    pub missing: Vec<String>,
    /// Not in the English catalog, probably misspelt or outdated.
    pub unknown: Vec<String>,
    /// Key, arguments in English, arguments in the translation. English is shown for these.
    pub placeholder_mismatch: Vec<(String, Vec<String>, Vec<String>)>,
    pub errors: Vec<SyntaxError>,
}
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Coverage {
    pub translated: usize,
    pub total: usize,
    pub reviewed: bool,
}
impl Coverage {
    /// Rounded down, so that 100 means complete.
    pub fn percent(&self) -> usize {
        (self.translated * 100).checked_div(self.total).unwrap_or(0)
    }
}
#[derive(Debug, Clone)]
pub struct I18n {
    locales: Vec<Locale>,
    catalogs: BTreeMap<String, Catalog>,
    /// Current language, its relatives, English.
    chain: Vec<String>,
}
impl Default for I18n {
    fn default() -> Self {
        Self::new()
    }
}
impl I18n {
    /// The embedded catalogs, in English.
    pub fn new() -> Self {
        let catalogs = EMBEDDED.iter().map(|(c, t)| ((*c).to_owned(), Catalog::parse(t))).collect();
        Self { locales: locales().to_vec(), catalogs, chain: vec!["en".into()] }
    }
    pub fn locales(&self) -> &[Locale] {
        &self.locales
    }
    pub fn locale(&self) -> &Locale {
        self.locales.iter().find(|l| l.code == self.chain[0]).unwrap_or(&self.locales[0])
    }
    pub fn catalog(&self, code: &str) -> Option<&Catalog> {
        self.catalogs.get(code)
    }
    /// Best available language for a system setting such as `it_IT.UTF-8`, `de-AT` or `zh-Hant-HK`.
    pub fn best_match(&self, wanted: &str) -> Option<&Locale> {
        let w = wanted.split(['.', '@']).next().unwrap_or("").replace('_', "-").to_lowercase();
        let find = |c: &str| self.locales.iter().find(|l| l.code.eq_ignore_ascii_case(c));
        let base = w.split('-').next().unwrap_or("");
        let alias = match base {
            "zh" if ["hant", "tw", "hk", "mo"].iter().any(|x| w.split('-').any(|p| p == *x)) => "zh-TW",
            "zh" => "zh-CN",
            "pt" => "pt-BR",
            "no" | "nn" => "nb",
            "iw" => "he",
            "in" => "id",
            b => b,
        };
        find(&w).or_else(|| find(alias))
    }
    /// Switches the language; unknown ones leave it unchanged and return `false`.
    pub fn select(&mut self, wanted: &str) -> bool {
        let Some(code) = self.best_match(wanted).map(|l| l.code.clone()) else { return false };
        self.chain = vec![code.clone()];
        // A user's `de-AT` file only needs the differences from `de`.
        if let Some((base, _)) = code.split_once('-')
            && self.catalogs.contains_key(base)
        {
            self.chain.push(base.into());
        }
        if code != "en" {
            self.chain.push("en".into());
        }
        true
    }
    /// Adds a user's catalog. Its messages replace the embedded ones of the same language.
    pub fn add_catalog(&mut self, code: &str, text: &str) -> Result<CatalogReport> {
        let ok =
            !code.is_empty() && code.len() <= 35 && code.split('-').all(|p| !p.is_empty() && p.bytes().all(|b| b.is_ascii_alphanumeric()));
        if !ok {
            return Err(LibraryError::Invalid(format!("'{code}' is not a language code such as 'de' or 'pt-BR'")));
        }
        let new = Catalog::parse(text);
        let code = match self.locales.iter().find(|l| l.code.eq_ignore_ascii_case(code)) {
            Some(l) => l.code.clone(),
            None => {
                let like = new.header.get("plural").map_or(code, |v| v);
                let mut l = self.best_match(like).unwrap_or(&self.locales[0]).clone();
                l.code = code.into();
                l.name = new.header.get("name").map_or(code, |v| v).into();
                if let Some(d) = new.header.get("direction") {
                    l.rtl = d == "rtl";
                }
                self.locales.push(l);
                code.into()
            }
        };
        let mut report = self.compare(&new);
        let old = self.catalogs.entry(code).or_default();
        // A few reviewed messages do not make the whole language reviewed.
        if old.messages.is_empty() || old.messages.keys().all(|k| new.messages.contains_key(k)) {
            old.header.extend(new.header);
        }
        old.messages.extend(new.messages);
        report.missing.retain(|k| !old.messages.contains_key(k));
        Ok(report)
    }
    /// Loads all `<locale>.ftl` files of a folder; returns readable problems.
    pub fn load_dir(&mut self, dir: &Path) -> Result<Vec<String>> {
        let rd = match std::fs::read_dir(dir) {
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(vec![]),
            r => r.map_err(LibraryError::io("list", dir))?,
        };
        let mut files: Vec<_> = rd.flatten().map(|f| f.path()).filter(|p| p.extension().is_some_and(|e| e == "ftl")).collect();
        files.sort();
        let mut out = vec![];
        for f in files {
            let code = f.file_stem().and_then(|s| s.to_str()).unwrap_or_default().to_owned();
            let text = crate::store::read_limited(&f, 16 << 20)
                .and_then(|b| String::from_utf8(b).map_err(|_| LibraryError::corrupt(f.display().to_string(), "it is not UTF-8 text")));
            match text.and_then(|t| self.add_catalog(&code, &t)) {
                Err(e) => out.push(e.to_string()),
                Ok(r) => {
                    out.extend(r.errors.iter().map(|e| format!("{code}.ftl line {}: {}", e.line, e.message)));
                    out.extend(r.unknown.iter().map(|k| format!("{code}.ftl: the key '{k}' does not exist")));
                    let args = r.placeholder_mismatch.iter();
                    out.extend(args.map(|(k, want, got)| format!("{code}.ftl: '{k}' needs the arguments {want:?} but has {got:?}")));
                }
            }
        }
        Ok(out)
    }
    fn english(&self) -> Option<&Catalog> {
        self.catalogs.get("en")
    }
    fn compare(&self, c: &Catalog) -> CatalogReport {
        let mut r = CatalogReport { errors: c.errors.clone(), ..Default::default() };
        let Some(en) = self.english() else { return r };
        r.missing = en.keys().filter(|k| !c.messages.contains_key(*k)).map(Into::into).collect();
        for k in c.keys() {
            if !en.messages.contains_key(k) {
                r.unknown.push(k.into());
                continue;
            }
            let (want, got) = (en.placeholders(k), c.placeholders(k));
            if want != got {
                let own = |s: BTreeSet<&str>| s.into_iter().map(Into::into).collect();
                r.placeholder_mismatch.push((k.into(), own(want), own(got)));
            }
        }
        r
    }
    pub fn report(&self, code: &str) -> CatalogReport {
        self.compare(self.catalogs.get(code).unwrap_or(&Catalog::default()))
    }
    pub fn coverage(&self, code: &str) -> Coverage {
        let r = self.report(code);
        let total = self.english().map_or(0, |e| e.messages.len());
        let reviewed = code == "en" || self.catalogs.get(code).is_some_and(Catalog::is_reviewed);
        Coverage { translated: total - r.missing.len() - r.placeholder_mismatch.len(), total, reviewed }
    }
    /// For the language list: `English`, `Deutsch (24 %, unreviewed)`.
    pub fn display_name(&self, code: &str) -> String {
        let name = self.locales.iter().find(|l| l.code == code).map_or(code, |l| &l.name);
        let c = self.coverage(code);
        match (code, c.reviewed) {
            ("en", _) => name.into(),
            (_, true) => format!("{name} ({} %)", c.percent()),
            (_, false) => format!("{name} ({} %, unreviewed)", c.percent()),
        }
    }

    // ------------------------------------------------------------ messages

    fn find(&self, key: &str) -> Option<(&Locale, &[Part])> {
        for code in &self.chain {
            let Some(p) = self.catalogs.get(code).and_then(|c| c.messages.get(key)) else { continue };
            let fits = || {
                self.english().is_none_or(|e| !e.messages.contains_key(key) || e.placeholders(key) == self.catalogs[code].placeholders(key))
            };
            if code == "en" || fits() {
                let l = self.locales.iter().find(|l| l.code == *code).unwrap_or(&self.locales[0]);
                return Some((l, p));
            }
        }
        None
    }
    /// Text without arguments. An unknown key is shown itself, so that it is noticed.
    pub fn tr<'a>(&'a self, key: &'a str) -> Cow<'a, str> {
        match self.find(key) {
            Some((_, [Part::Text(t)])) => Cow::Borrowed(t),
            Some(_) => Cow::Owned(self.tr_with(key, &[])),
            None => Cow::Borrowed(key),
        }
    }
    pub fn tr_with(&self, key: &str, args: &[(&str, Arg)]) -> String {
        let Some((l, p)) = self.find(key) else { return key.into() };
        let mut out = String::new();
        write_parts(p, l, args, &mut out);
        out
    }

    // ------------------------------------------------------------ numbers and dates

    pub fn number(&self, v: f64, decimals: usize) -> String {
        self.locale().number(v, decimals)
    }
    /// At most `decimals` digits, without zeros at the end: for values in input fields.
    pub fn short_number(&self, v: f64, decimals: usize) -> String {
        let s = self.locale().number(v, decimals);
        if decimals == 0 || !v.is_finite() {
            return s;
        }
        s.trim_end_matches('0').trim_end_matches(self.locale().decimal).into()
    }
    /// Reads what a person typed. The decimal separator of the language and the point both work:
    /// without the former, a single point is a decimal point, never a thousands separator.
    pub fn parse_number(&self, s: &str) -> Option<f64> {
        let l = self.locale();
        let s: String = s.chars().filter(|c| !c.is_whitespace()).collect();
        let plain = if s.contains(l.decimal) {
            s.replace(l.group, "").replace(l.decimal, ".")
        } else if s.matches('.').count() > 1 || (s.contains(l.group) && l.group != '.') {
            s.replace(l.group, "")
        } else {
            s
        };
        let ok = plain.bytes().all(|b| b.is_ascii_digit() || b"+-.".contains(&b));
        if ok { plain.parse().ok() } else { None }
    }
    pub fn date(&self, d: chrono::NaiveDate) -> String {
        d.format(&self.locale().date).to_string()
    }
    /// 24-hour time in all languages.
    pub fn date_time(&self, t: chrono::NaiveDateTime) -> String {
        format!("{} {}", self.date(t.date()), t.format("%H:%M"))
    }
}
impl Locale {
    pub fn number(&self, v: f64, decimals: usize) -> String {
        let s = format!("{:.*}", decimals, v.abs());
        if !v.is_finite() {
            return format!("{v}");
        }
        let (int, frac) = s.split_once('.').unwrap_or((&s, ""));
        let zero = s.bytes().all(|b| b == b'0' || b == b'.');
        let mut out = String::from(if v < 0.0 && !zero { "-" } else { "" });
        for (i, c) in int.chars().enumerate() {
            if i > 0 && (int.len() - i) % 3 == 0 && int.len() >= self.group_from {
                out.push(self.group);
            }
            out.push(c);
        }
        if !frac.is_empty() {
            out.push(self.decimal);
            out.push_str(frac);
        }
        out
    }
}
fn write_parts(parts: &[Part], l: &Locale, args: &[(&str, Arg)], out: &mut String) {
    let arg = |n: &str| args.iter().find(|a| a.0 == n).map(|a| &a.1);
    for p in parts {
        match p {
            Part::Text(t) => out.push_str(t),
            Part::Var(v) => match arg(v) {
                Some(Arg::Text(t)) => out.push_str(t),
                Some(Arg::Number(n, d)) => out.push_str(&l.number(*n, *d)),
                None => out.push_str(&format!("{{${v}}}")),
            },
            Part::Select { var, variants, default } => {
                let by = |k: &str| variants.iter().find(|v| v.0 == k);
                let hit = match arg(var) {
                    Some(Arg::Text(t)) => by(t),
                    Some(Arg::Number(n, d)) => {
                        by(&format!("{n:.*}", *d)).or_else(|| by(&format!("{n}"))).or_else(|| by(l.plural.category(*n, *d).name()))
                    }
                    None => None,
                };
                write_parts(&hit.unwrap_or(&variants[*default]).1, l, args, out);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use proptest::prelude::*;
    fn cats(code: &str, v: &[f64]) -> Vec<&'static str> {
        let i = I18n::new();
        let p = i.locales().iter().find(|l| l.code == code).unwrap().plural;
        v.iter().map(|v| p.category(*v, 0).name()).collect()
    }
    #[test]
    fn plural_rules() {
        let n = [0., 1., 2., 3., 5., 11., 12., 21., 22., 101., 102., 103., 1_000_000.];
        let table = [
            ("ja", "other other other other other other other other other other other other other"),
            ("en", "other one other other other other other other other other other other other"),
            ("it", "other one other other other other other other other other other other many"),
            ("fr", "one one other other other other other other other other other other many"),
            ("pl", "many one few few many many many many few many few few many"),
            ("cs", "other one few few other other other other other other other other other"),
            ("ro", "few one few few few few few other other few few few other"),
            ("ru", "many one few few many many many one few one few few many"),
            ("ar", "zero one two few few many many many many other other few other"),
            ("he", "other one two other other other other other other other other other other"),
            ("sl", "other one two few other other other other other one two few other"),
            ("hr", "other one few few other other other one few one few few other"),
        ];
        for (code, want) in table {
            assert_eq!(cats(code, &n).join(" "), want, "{code}");
        }
        use PluralRule as P;
        assert_eq!(P::OneInteger.category(1.0, 1), Category::Other);
        assert_eq!(P::One.category(1.0, 1), Category::One);
        assert_eq!(P::ZeroOneMany.category(1.5, 1), Category::One);
        assert_eq!(P::Czech.category(1.5, 1), Category::Many);
        assert_eq!(P::Polish.category(2.0, 1), Category::Other);
        assert_eq!(P::Slovenian.category(5.5, 1), Category::Few);
        assert_eq!(P::Croatian.category(0.1, 1), Category::One);
        assert_eq!(P::OneInteger.category(-1.0, 0), Category::One);
        assert_eq!(P::Russian.category(f64::NAN, 0), Category::Other);
    }
    #[test]
    fn messages() {
        let mut i = I18n::new();
        let text = "a = Plain\nb = { $n ->\n    [0] none\n    [one] { $n } thing\n   *[other] { $n } things\n} in { $place }\nc = two\n  lines { \"{\" }x{ \"}\" }\n\n# note\nd = { $k ->\n [warn] W\n *[x] X\n}\n";
        assert_eq!(i.add_catalog("en", text).unwrap().errors, []);
        assert_eq!(i.tr("a"), "Plain");
        assert_eq!(i.tr("c"), "two\nlines {x}");
        assert_eq!(i.tr_with("b", &[("n", 0.into()), ("place", "box".into())]), "none in box");
        assert_eq!(i.tr_with("b", &[("n", 1.into()), ("place", "box".into())]), "1 thing in box");
        assert_eq!(i.tr_with("b", &[("n", 1234.into())]), "1,234 things in {$place}");
        assert_eq!(i.tr_with("d", &[("k", "warn".into())]), "W");
        assert_eq!(i.tr("d"), "X");
        assert_eq!(i.tr("no-such-key"), "no-such-key");
    }
    #[test]
    fn syntax_errors_do_not_spoil_the_rest() {
        let bad = "good = yes\nno equals sign\nx y = z\nopen = { $a\nmore = a } b\nempty =\nnodefault = { $n ->\n [one] a\n}\ntwice = { $n ->\n *[one] a\n *[other] b\n}\nsame = { $n ->\n [one] a\n *[one] b\n}\ngood = again\nq = { \"open }\nlast = fine\n";
        let c = Catalog::parse(bad);
        assert_eq!(c.keys().collect::<Vec<_>>(), ["good", "last"]);
        assert_eq!(c.errors.iter().map(|e| e.line).collect::<Vec<_>>(), [2, 3, 4, 5, 6, 7, 10, 14, 18, 19]);
    }
    #[test]
    fn fallback_and_mismatch() {
        let mut i = I18n::new();
        i.add_catalog("en", "x-hello = Hello { $name }\nx-bye = Bye\n").unwrap();
        let r = i.add_catalog("de-AT", "x-hello = Servus { $nmae }\nx-typo = ?\naction-save = Sichern\n").unwrap();
        assert_eq!((r.placeholder_mismatch.len(), r.unknown), (1, vec!["x-typo".to_owned()]));
        assert!(i.select("de_AT.UTF-8"));
        assert_eq!(i.tr("action-save"), "Sichern");
        assert_eq!(i.tr("action-cancel"), "Abbrechen", "falls back to de");
        assert_eq!(i.tr("x-bye"), "Bye");
        assert_eq!(i.tr_with("x-hello", &[("name", "A".into())]), "Hello A", "a wrong argument falls back");
        assert_eq!(i.number(1.5, 1), "1,5");
        assert!(!i.select("xx") && i.locale().code == "de-AT");
        assert!(i.add_catalog("../x", "").is_err());
    }
    #[test]
    fn language_matching() {
        let i = I18n::new();
        for (w, c) in [
            ("it_IT.UTF-8", "it"),
            ("pt-PT", "pt-BR"),
            ("zh-Hant-HK", "zh-TW"),
            ("zh", "zh-CN"),
            ("no", "nb"),
            ("EN-us", "en"),
            ("sr@latin", ""),
        ] {
            assert_eq!(i.best_match(w).map_or("", |l| &l.code), c, "{w}");
        }
        assert!(i.best_match("C").is_none());
    }
    #[test]
    fn user_files() {
        let d = tempfile::tempdir().unwrap();
        let w = |n: &str, t: &[u8]| std::fs::write(d.path().join(n), t).unwrap();
        w("fa.ftl", "# name: فارسی\n# direction: rtl\n# plural: fr\naction-save = ذخیره\nbroken\n".as_bytes());
        w("de.ftl", b"# status: reviewed\naction-save = Merken\n");
        w("sv.ftl", b"\xff\xfe");
        w("notes.txt", b"ignored");
        let mut i = I18n::new();
        assert_eq!(i.load_dir(d.path()).unwrap().len(), 2);
        assert!(i.load_dir(&d.path().join("none")).unwrap().is_empty());
        assert!(!i.coverage("de").reviewed, "one line does not review the language");
        assert!(i.select("fa") && i.locale().rtl && i.locale().plural == PluralRule::ZeroOneMany);
        assert_eq!((i.tr("action-save").as_ref(), i.tr("action-cancel").as_ref()), ("ذخیره", "Cancel"));
        assert!(i.display_name("fa").starts_with("فارسی ("));
    }
    #[test]
    fn numbers_and_dates() {
        let mut i = I18n::new();
        let d = chrono::NaiveDate::from_ymd_opt(2026, 3, 9).unwrap();
        assert_eq!((i.number(-1234567.891, 2), i.date(d)), ("-1,234,567.89".into(), "9 Mar 2026".into()));
        assert_eq!(i.parse_number("1,234.5"), Some(1234.5));
        assert_eq!(i.parse_number("1,234"), Some(1234.0));
        i.select("it");
        assert_eq!((i.number(1234.5, 2), i.date(d)), ("1.234,50".into(), "09/03/2026".into()));
        assert_eq!((i.short_number(0.1, 4), i.short_number(100.0, 2), i.short_number(-0.001, 2)), ("0,1".into(), "100".into(), "0".into()));
        for (s, v) in [
            ("0,1", Some(0.1)),
            ("0.1", Some(0.1)),
            ("1.234,5", Some(1234.5)),
            ("1.234.567", Some(1234567.0)),
            (" -3 ", Some(-3.0)),
            ("a", None),
            ("inf", None),
            ("", None),
            ("1,2,3", None),
        ] {
            assert_eq!(i.parse_number(s), v, "{s}");
        }
        assert_eq!(i.date_time(d.and_hms_opt(17, 5, 0).unwrap()), "09/03/2026 17:05");
        i.select("es");
        assert_eq!((i.number(1234.0, 0), i.number(12345.0, 0)), ("1234".into(), "12.345".into()));
    }
    #[test]
    fn shipped_catalogs() {
        let i = I18n::new();
        assert!(i.locales().len() >= 32 && EMBEDDED.len() == i.locales().len());
        let total = i.coverage("en").total;
        assert!(total >= 250, "{total}");
        for l in i.locales() {
            let (r, c) = (i.report(&l.code), i.coverage(&l.code));
            assert_eq!((r.errors, r.placeholder_mismatch, r.unknown), (vec![], vec![], vec![]), "{}", l.code);
            assert!(c.translated >= 60, "{} {}", l.code, c.translated);
            if l.code != "en" {
                assert_eq!(i.catalog(&l.code).unwrap().header["status"], "machine-drafted, needs native review");
                assert!(!c.reviewed && i.display_name(&l.code).ends_with(" %, unreviewed)"));
            }
        }
        assert_eq!(i.coverage("it").percent(), 100, "{:?}", i.report("it").missing);
        assert_eq!(i.display_name("en"), "English");
        assert_eq!(i.locales().iter().filter(|l| l.rtl).map(|l| l.code.as_str()).collect::<Vec<_>>(), ["ar", "he"]);
    }
    #[test]
    fn plural_variants_match_the_language() {
        // Every message with a selection must have only categories its language produces.
        let i = I18n::new();
        for l in i.locales() {
            let used: BTreeSet<_> = (0..2_000).chain([1_000_000]).map(|n| l.plural.category(f64::from(n), 0).name()).collect();
            let c = i.catalog(&l.code).unwrap();
            for (k, m) in &c.messages {
                for p in m {
                    let Part::Select { variants, .. } = p else { continue };
                    for (v, _) in variants {
                        assert!(v.parse::<f64>().is_ok() || v == "other" || used.contains(v.as_str()), "{} {k} [{v}]", l.code);
                    }
                }
            }
        }
    }
    proptest! {
        #[test]
        fn parser_never_panics(s in "([a-z]{1,3}|=|\\{|\\}|\\$|->|\\[|\\]|\\*|\"| |\n|\n ){0,40}") {
            let mut i = I18n::new();
            let c = Catalog::parse(&s);
            let keys: Vec<String> = c.keys().map(Into::into).collect();
            i.add_catalog("en", &s).unwrap();
            for k in keys {
                i.tr_with(&k, &[("a", 1.into())]);
            }
        }
        #[test]
        fn numbers_read_back(v in -1e9f64..1e9, n in 0usize..32) {
            let mut i = I18n::new();
            let code = i.locales()[n].code.clone();
            i.select(&code);
            let s = i.number(v, 3);
            prop_assert!((i.parse_number(&s).unwrap() - v).abs() < 0.001, "{} {}", code, s);
        }
    }
}
