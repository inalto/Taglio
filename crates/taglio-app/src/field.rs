//! Numeric entry with units, ranges, simple arithmetic and visible validation. Out-of-range or
//! malformed input is marked and never applied or clamped.
use eframe::egui::{self, Color32, Response, Ui};

/// Evaluate `1.5*(2+3)`, `1/4in`, `10mm`; the result is in millimetres when a unit is given.
pub fn eval(s: &str, unit_mm: f64) -> Result<f64, String> {
    let s = s.trim().replace(',', ".");
    let mut p = Parser { s: s.as_bytes(), i: 0, unit: unit_mm };
    let v = p.sum()?;
    p.ws();
    if p.i < p.s.len() {
        return Err(format!("unexpected '{}'", &s[p.i..]));
    }
    if v.is_finite() { Ok(v) } else { Err("not a finite number".into()) }
}
struct Parser<'a> {
    s: &'a [u8],
    i: usize,
    unit: f64,
}
impl Parser<'_> {
    fn ws(&mut self) {
        while self.s.get(self.i).is_some_and(|c| c.is_ascii_whitespace()) {
            self.i += 1;
        }
    }
    fn eat(&mut self, c: u8) -> bool {
        self.ws();
        let ok = self.s.get(self.i) == Some(&c);
        self.i += usize::from(ok);
        ok
    }
    fn sum(&mut self) -> Result<f64, String> {
        let mut v = self.product()?;
        loop {
            if self.eat(b'+') {
                v += self.product()?;
            } else if self.eat(b'-') {
                v -= self.product()?;
            } else {
                return Ok(v);
            }
        }
    }
    fn product(&mut self) -> Result<f64, String> {
        let mut v = self.atom()?;
        loop {
            if self.eat(b'*') {
                v *= self.atom()?;
            } else if self.eat(b'/') {
                v /= self.atom()?;
            } else {
                return Ok(v);
            }
        }
    }
    fn atom(&mut self) -> Result<f64, String> {
        if self.eat(b'-') {
            return Ok(-self.atom()?);
        }
        let v = if self.eat(b'(') {
            let v = self.sum()?;
            if !self.eat(b')') {
                return Err("missing )".into());
            }
            v
        } else {
            self.ws();
            let a = self.i;
            while self.s.get(self.i).is_some_and(|c| c.is_ascii_digit() || *c == b'.') {
                self.i += 1;
            }
            std::str::from_utf8(&self.s[a..self.i]).ok().and_then(|t| t.parse().ok()).ok_or("enter a number")?
        };
        self.ws();
        let rest = &self.s[self.i..];
        for (name, mm) in [("mm", 1.0), ("cm", 10.0), ("in", 25.4), ("\"", 25.4)] {
            if rest.starts_with(name.as_bytes()) {
                self.i += name.len();
                return Ok(v * mm / self.unit);
            }
        }
        Ok(v)
    }
}
pub struct Num<'a> {
    value: &'a mut f64,
    min: f64,
    max: f64,
    decimals: usize,
    suffix: &'a str,
    /// Display units per stored unit.
    factor: f64,
    width: f32,
    unit_mm: f64,
    mixed: bool,
    label: Option<&'a str>,
}
impl<'a> Num<'a> {
    pub fn new(value: &'a mut f64) -> Self {
        Self {
            value,
            min: f64::MIN,
            max: f64::MAX,
            decimals: 2,
            suffix: "",
            factor: 1.0,
            width: 64.0,
            unit_mm: 1.0,
            mixed: false,
            label: None,
        }
    }
    /// Allowed range in stored units.
    pub fn range(mut self, min: f64, max: f64) -> Self {
        (self.min, self.max) = (min, max);
        self
    }
    pub fn decimals(mut self, d: usize) -> Self {
        self.decimals = d;
        self
    }
    pub fn suffix(mut self, s: &'a str) -> Self {
        self.suffix = s;
        self
    }
    pub fn length(mut self, u: taglio_document::geometry::units::LengthUnit) -> Self {
        self.factor = u.from_mm(1.0);
        self.unit_mm = u.to_mm(1.0);
        self.suffix = u.suffix();
        self.decimals = if self.factor == 1.0 { 3 } else { 4 };
        self
    }
    pub fn speed(mut self, u: taglio_document::geometry::units::SpeedUnit) -> Self {
        self.factor = u.display(taglio_document::geometry::units::MmPerSec(1.0));
        self.suffix = u.suffix();
        self
    }
    pub fn width(mut self, w: f32) -> Self {
        self.width = w;
        self
    }
    /// Accessible name for screen readers.
    pub fn named(mut self, l: &'a str) -> Self {
        self.label = Some(l);
        self
    }
    pub fn mixed(mut self, m: bool) -> Self {
        self.mixed = m;
        self
    }
    fn format(&self) -> String {
        if self.mixed {
            return String::new();
        }
        let s = format!("{:.*}", self.decimals, *self.value * self.factor);
        if s.contains('.') { s.trim_end_matches('0').trim_end_matches('.').to_owned() } else { s }
    }
    /// Returns the response; `changed()` is true only when a valid new value was committed.
    pub fn show(self, ui: &mut Ui) -> Response {
        let id = ui.next_auto_id().with("num");
        ui.skip_ahead_auto_ids(1);
        let editing: Option<String> = ui.data(|d| d.get_temp(id));
        let mut text = editing.clone().unwrap_or_else(|| self.format());
        let check = |t: &str| -> Result<f64, String> {
            let v = eval(t, self.unit_mm)? / self.factor;
            if v < self.min - 1e-9 || v > self.max + 1e-9 {
                let (a, b) = (self.min * self.factor, self.max * self.factor);
                return Err(if self.max > 1e15 {
                    format!("must be at least {a:.4}")
                } else if self.min < -1e15 {
                    format!("must be at most {b:.4}")
                } else {
                    format!("allowed range: {a:.4} to {b:.4}")
                });
            }
            Ok(v)
        };
        let error = editing.as_ref().and_then(|t| check(t).err());
        let mut edit =
            egui::TextEdit::singleline(&mut text).id(id.with("edit")).desired_width(self.width).align(egui::Align2::RIGHT_CENTER);
        if error.is_some() {
            edit = edit.text_color(Color32::from_rgb(220, 50, 40));
        }
        let mut r = ui
            .horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = 3.0;
                let r = ui.add(edit);
                if !self.suffix.is_empty() {
                    ui.add(egui::Label::new(egui::RichText::new(self.suffix).small().weak()).selectable(false));
                }
                r
            })
            .inner;
        if let Some(l) = self.label {
            r.widget_info(|| egui::WidgetInfo::labeled(egui::accesskit::Role::TextInput, true, l));
        }
        let had_change = r.changed();
        r.flags.remove(egui::response::Flags::CHANGED);
        if had_change {
            ui.data_mut(|d| d.insert_temp(id, text.clone()));
        }
        if r.lost_focus() {
            let cancelled = ui.input(|i| i.key_pressed(egui::Key::Escape));
            if let (false, Some(Ok(v))) = (cancelled, editing.as_deref().map(check))
                && (v != *self.value || self.mixed)
            {
                *self.value = v;
                r.mark_changed();
            }
            ui.data_mut(|d| d.remove::<String>(id));
        }
        // Up and down step by one unit in the last useful digit.
        if r.has_focus() {
            let step = ui.input(|i| i32::from(i.key_pressed(egui::Key::ArrowUp)) - i32::from(i.key_pressed(egui::Key::ArrowDown)));
            if step != 0
                && let Ok(v) = check(&text)
            {
                let v = v + step as f64 / self.factor;
                if v >= self.min && v <= self.max {
                    *self.value = v;
                    ui.data_mut(|d| d.remove::<String>(id));
                    r.mark_changed();
                }
            }
        }
        if let Some(e) = error {
            ui.painter().rect_stroke(
                r.rect.expand(1.0),
                3.0,
                egui::Stroke::new(1.5, Color32::from_rgb(220, 50, 40)),
                egui::StrokeKind::Outside,
            );
            r = r.on_hover_text(e);
        }
        r
    }
}
/// Labelled row inside a two-column grid.
pub fn row(ui: &mut Ui, label: &str, f: impl FnOnce(&mut Ui) -> Response) -> Response {
    let l = ui.label(label);
    let r = f(ui).labelled_by(l.id);
    ui.end_row();
    r
}
#[cfg(test)]
mod tests {
    use super::eval;
    #[test]
    fn expressions() {
        assert_eq!(eval("1+2*3", 1.0), Ok(7.0));
        assert_eq!(eval("(1+2)*-3", 1.0), Ok(-9.0));
        assert_eq!(eval("1in", 1.0), Ok(25.4));
        assert_eq!(eval("25.4 mm", 25.4), Ok(1.0));
        assert_eq!(eval("1,5", 1.0), Ok(1.5));
        for bad in ["", "abc", "1/0", "2+", "(1", "3 4"] {
            assert!(eval(bad, 1.0).is_err(), "{bad}");
        }
    }
}
