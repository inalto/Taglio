//! Command templates.
//!
//! `{name}` inserts a value. `{name?}` drops the whole blank-separated word when the value is
//! unavailable or, with modal suppression, unchanged. `{{` and `}}` are literal braces.
use serde::Serialize;

macro_rules! vars {
    ($($v:ident = $n:literal),* $(,)?) => {
        #[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
        pub enum Var { $($v),* }
        impl Var {
            pub const ALL: &'static [Var] = &[$(Var::$v),*];
            pub fn name(self) -> &'static str { match self { $(Var::$v => $n),* } }
        }
    };
}
vars! {
    X = "x", Y = "y", Z = "z", I = "i", J = "j", Speed = "speed", Feed = "feed", Feedrate = "feedrate", Power = "power", Rpm = "rpm",
    Dwell = "dwell", Tool = "tool", Frequency = "frequency", QPulse = "q_pulse",
    OnDelay = "laser_on_delay", OffDelay = "laser_off_delay", EndDelay = "mark_end_delay", CornerDelay = "polygon_delay", ProbeX = "probe_x", ProbeY = "probe_y", ProbeZ = "probe_z",
    Operation = "operation", Pass = "pass", LaserMode = "laser_mode",
}
/// Position is one-based and counts characters.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, thiserror::Error)]
#[error("line {line}, column {column}: {message}")]
pub struct TemplateDiagnostic {
    pub line: usize,
    pub column: usize,
    pub message: String,
}
#[derive(Debug, Clone, PartialEq)]
pub(crate) enum Piece {
    Text(String),
    Var { var: Var, optional: bool, line: usize, column: usize },
}
#[derive(Debug, Clone, PartialEq, Default)]
pub(crate) struct Word {
    space: String,
    pub(crate) pieces: Vec<Piece>,
}
#[derive(Debug, Clone, PartialEq, Default)]
pub struct Template {
    pub(crate) lines: Vec<Vec<Word>>,
}
#[derive(Debug, Clone, PartialEq)]
pub enum Value {
    Set(String),
    /// Same as the last one sent.
    Unchanged(String),
    Missing,
}
impl Template {
    pub fn parse(src: &str) -> Result<Self, Vec<TemplateDiagnostic>> {
        let (mut lines, mut errs) = (vec![], vec![]);
        for (li, text) in src.lines().enumerate() {
            let line = li + 1;
            let ch: Vec<char> = text.chars().collect();
            let (mut words, mut w, mut buf) = (vec![], Word::default(), String::new());
            let mut i = 0;
            while i < ch.len() {
                let c = ch[i];
                let mut err = |column: usize, message: String| errs.push(TemplateDiagnostic { line, column: column + 1, message });
                match c {
                    '{' | '}' if ch.get(i + 1) == Some(&c) => {
                        buf.push(c);
                        i += 2;
                    }
                    '}' => {
                        err(i, "'}' without a matching '{'; write '}}' for a literal brace".into());
                        i += 1;
                    }
                    '{' => {
                        let Some(len) = ch[i + 1..].iter().position(|c| matches!(c, '}' | '{')).filter(|n| ch[i + 1 + n] == '}') else {
                            err(i, "'{' is never closed; write '{{' for a literal brace".into());
                            i = ch.len();
                            continue;
                        };
                        let raw: String = ch[i + 1..i + 1 + len].iter().collect();
                        let (name, optional) = raw.strip_suffix('?').map_or((raw.as_str(), false), |n| (n, true));
                        match Var::ALL.iter().find(|v| v.name() == name) {
                            Some(&var) => {
                                if !buf.is_empty() {
                                    w.pieces.push(Piece::Text(std::mem::take(&mut buf)));
                                }
                                w.pieces.push(Piece::Var { var, optional, line, column: i + 1 });
                            }
                            None => err(i, format!("unknown variable '{name}'")),
                        }
                        i += len + 2;
                    }
                    c if c.is_whitespace() => {
                        if !buf.is_empty() {
                            w.pieces.push(Piece::Text(std::mem::take(&mut buf)));
                        }
                        if !w.pieces.is_empty() {
                            words.push(std::mem::take(&mut w));
                        }
                        w.space.push(c);
                        i += 1;
                    }
                    c => {
                        buf.push(c);
                        i += 1;
                    }
                }
            }
            if !buf.is_empty() {
                w.pieces.push(Piece::Text(buf));
            }
            if !w.pieces.is_empty() {
                words.push(w);
            }
            lines.push(words);
        }
        if errs.is_empty() { Ok(Self { lines }) } else { Err(errs) }
    }
    pub fn uses(&self, v: Var) -> bool {
        self.lines.iter().any(|l| line_uses(l, v))
    }
    pub fn is_empty(&self) -> bool {
        self.lines.iter().all(|l| l.is_empty())
    }
    /// All lines with the values from `f`. Lines that end up empty are dropped.
    pub fn render(&self, f: &dyn Fn(Var) -> Value) -> Result<Vec<String>, TemplateDiagnostic> {
        let mut out = vec![];
        for l in &self.lines {
            let s = render_line(l, f)?;
            if !s.is_empty() {
                out.push(s);
            }
        }
        Ok(out)
    }
}
pub(crate) fn line_uses(l: &[Word], v: Var) -> bool {
    l.iter().flat_map(|w| &w.pieces).any(|p| matches!(p, Piece::Var { var, .. } if *var == v))
}
pub(crate) fn render_line(l: &[Word], f: &dyn Fn(Var) -> Value) -> Result<String, TemplateDiagnostic> {
    let mut out = String::new();
    'word: for w in l {
        let mark = out.len();
        if mark > 0 {
            out.push_str(&w.space);
        }
        for p in &w.pieces {
            match p {
                Piece::Text(t) => out.push_str(t),
                Piece::Var { var, optional, line, column } => match f(*var) {
                    Value::Set(s) => out.push_str(&s),
                    Value::Unchanged(s) if !optional => out.push_str(&s),
                    Value::Missing if !optional => {
                        return Err(TemplateDiagnostic {
                            line: *line,
                            column: *column,
                            message: format!("'{}' has no value here", var.name()),
                        });
                    }
                    _ => {
                        out.truncate(mark);
                        continue 'word;
                    }
                },
            }
        }
    }
    Ok(out)
}
