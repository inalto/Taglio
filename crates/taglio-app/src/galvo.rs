//! Guided correction of the lens distortion of a galvo head: mark a pattern, enter where the crosses
//! landed, check the result. The correction belongs to the device and is applied to every job.
use crate::app::{App, Level};
use crate::dialogs::{Dialog, show_buttons};
use crate::field::Num;
use crate::i18n::tr;
use crate::messages::localize;
use crate::theme;
use eframe::egui::{self, RichText, Ui};
use taglio_document::ProcessSettings;
use taglio_document::device::DeviceProfile;
use taglio_document::geometry::{Affine, Point};
use taglio_production::galvo::{CorrectionKind, GalvoCorrection};
use taglio_production::generators::FieldTest;

const OPTION: &str = "galvo_correction";

/// From machine coordinates to the field: zero in the middle, X to the right, Y upwards.
pub fn to_field(d: &DeviceProfile) -> Affine {
    Affine::translate((-d.width / 2.0, -d.height / 2.0)) * d.to_machine().inverse()
}
/// The correction stored for a device.
pub fn active(d: &DeviceProfile) -> Result<Option<GalvoCorrection>, String> {
    let Some(j) = d.options.get(OPTION) else { return Ok(None) };
    GalvoCorrection::from_json(j)
        .map(Some)
        .map_err(|_| "the lens correction of this device is damaged; remove it or import it again".into())
}
pub fn store(d: &mut DeviceProfile, c: Option<&GalvoCorrection>) -> Result<(), String> {
    match c {
        Some(c) => d.options.insert(OPTION.into(), c.to_json().map_err(|e| e.to_string())?),
        None => d.options.remove(OPTION),
    };
    Ok(())
}
pub struct Setup {
    /// Crosses per side; odd, so that one stands in the middle.
    points: u32,
    field: f64,
    /// Measured from the middle cross.
    measured: Vec<Point>,
    grid: bool,
    result: Option<Result<GalvoCorrection, String>>,
}
pub fn why_not(a: &App) -> Option<std::borrow::Cow<'static, str>> {
    a.prefs.selected().is_none().then(|| tr("why-device", "Set up a device first"))
}
pub fn open(a: &mut App) {
    let d = a.device();
    let mut s = Setup { points: 3, field: d.width.min(d.height), measured: vec![], grid: false, result: None };
    s.measured = s.nominal().unwrap_or_default();
    a.dialog = Some(Dialog::Galvo(s));
}
impl Setup {
    fn pattern(&self) -> FieldTest {
        let margin = (self.field * 0.05).max(1.0);
        let step = (self.field - 2.0 * margin) / f64::from(self.points - 1);
        let base = ProcessSettings::with_mode(taglio_document::ProcessMode::Line);
        FieldTest {
            field: self.field,
            points: self.points,
            margin,
            cross: (step * 0.4).min(6.0).min(margin * 2.0),
            base,
            ..Default::default()
        }
    }
    fn nominal(&self) -> Result<Vec<Point>, String> {
        let h = self.field / 2.0;
        self.pattern().nominal().map(|v| v.iter().map(|p| Point::new(p.x - h, p.y - h)).collect()).map_err(|e| e.to_string())
    }
    fn fit(&self) -> Result<GalvoCorrection, String> {
        let degree = match self.points {
            ..=3 => 2,
            4..=6 => 3,
            _ => 5,
        };
        let kind = if self.grid { CorrectionKind::Grid } else { CorrectionKind::Polynomial(degree) };
        GalvoCorrection::fit(&self.nominal()?, &self.measured, kind).map_err(|e| e.to_string())
    }
}
fn pattern(s: &Setup, a: &mut App) -> Result<(), String> {
    let mut q = s.pattern().generate().map_err(|e| e.to_string())?;
    let d = a.device();
    let move_by = Affine::translate(((d.width - s.field) / 2.0, (d.height - s.field) / 2.0));
    for x in &mut q.shapes {
        let x = std::sync::Arc::make_mut(x);
        x.transform = move_by * x.transform;
    }
    (q.workspace, q.device) = ((d.width, d.height), Some(d.id));
    a.replace(q, None);
    a.editor.mark_unsaved();
    Ok(())
}
fn save(a: &mut App, c: Option<&GalvoCorrection>) {
    let id = a.device().id;
    let r = match a.prefs.devices.iter_mut().find(|d| d.id == id) {
        Some(d) => store(d, c),
        None => return,
    };
    if a.report(r).is_some() {
        a.persist();
    }
}
pub fn dialog(s: &mut Setup, a: &mut App, ui: &mut Ui) -> bool {
    ui.label(RichText::new(tr("galvo-title", "Correct the lens field")).size(18.0).strong());
    ui.label(tr(
        "galvo-text",
        "Lenses of galvo heads bend straight lines. Mark the pattern, measure where the crosses are and enter it here. Only for galvo heads; a moving gantry needs no correction.",
    ));
    let now = active(&a.device());
    let used = !matches!(now, Ok(None));
    ui.separator();
    ui.horizontal_wrapped(|ui| {
        match &now {
            Ok(None) => ui.weak(tr("galvo-none", "No correction is active for this device.")),
            Ok(Some(c)) => ui.colored_label(
                theme::SAFE,
                format!(
                    "{} {:.2} → {:.2} mm",
                    tr("galvo-active", "A correction is active. Largest error at the crosses:"),
                    c.report.max_before,
                    c.report.max_after
                ),
            ),
            Err(e) => ui.colored_label(theme::DANGER, localize(e)),
        };
        if ui.button(tr("import", "Import…")).clicked()
            && let Some(p) = rfd::FileDialog::new().add_filter("JSON", &["json"]).pick_file()
        {
            let r = std::fs::read_to_string(p)
                .map_err(|e| e.to_string())
                .and_then(|j| GalvoCorrection::from_json(&j).map_err(|e| e.to_string()));
            if let Some(c) = a.report(r) {
                save(a, Some(&c));
            }
        }
        if let Ok(Some(c)) = &now
            && ui.button(tr("galvo-export", "Export…")).clicked()
            && let Some(p) = rfd::FileDialog::new().set_file_name("lens-correction.json").add_filter("JSON", &["json"]).save_file()
        {
            let r = c.to_json().map_err(|e| e.to_string()).and_then(|j| std::fs::write(p, j).map_err(|e| e.to_string()));
            a.report(r);
        }
        if used && ui.button(tr("galvo-remove", "Remove correction")).clicked() {
            save(a, None);
        }
    });
    ui.separator();
    ui.strong(tr("galvo-step1", "1. Mark the pattern"));
    let before = (s.points, s.field);
    ui.horizontal_wrapped(|ui| {
        ui.label(tr("galvo-field-size", "Field size"));
        Num::new(&mut s.field).range(10.0, 1000.0).suffix("mm").named("field").show(ui);
        ui.label(tr("galvo-points", "Crosses per side"));
        for n in [3, 5, 7, 9] {
            ui.selectable_value(&mut s.points, n, n.to_string());
        }
    });
    let nominal = s.nominal();
    if before != (s.points, s.field) {
        s.measured = nominal.clone().unwrap_or_default();
        s.result = None;
    }
    let nominal = match nominal {
        Ok(n) => n,
        Err(e) => {
            ui.colored_label(theme::DANGER, localize(&e));
            vec![]
        }
    };
    let mut keep = true;
    let dirty = a.editor.is_dirty();
    if ui
        .add_enabled(!nominal.is_empty() && !dirty, egui::Button::new(tr("galvo-make", "Open the pattern as a new project")))
        .on_disabled_hover_text(tr("gen-dirty", "Save or discard your changes first."))
        .on_hover_text(tr("galvo-make-hint", "Preview it and start it like any job. Then open this window again."))
        .clicked()
    {
        let r = pattern(s, a);
        keep = a.report(r).is_none();
    }
    ui.separator();
    ui.strong(tr("galvo-step2", "2. Enter the measured positions"));
    ui.weak(tr("galvo-measure", "Measure from the middle cross: X to the right, Y upwards. The numbers are marked beside the crosses."));
    if used {
        ui.colored_label(theme::WARN, tr("galvo-again", "A pattern marked now shows what is left of the error. To measure anew, remove the correction and mark the pattern without it."));
    }
    let mut changed = false;
    egui::ScrollArea::vertical().id_salt("galvo-points").max_height(260.0).show(ui, |ui| {
        egui::Grid::new("galvo-grid").num_columns(4).striped(true).show(ui, |ui| {
            ui.strong("#");
            ui.strong(tr("galvo-wanted", "Should be"));
            ui.strong("X");
            ui.strong("Y");
            ui.end_row();
            for (i, (n, m)) in nominal.iter().zip(&mut s.measured).enumerate() {
                ui.label((i + 1).to_string());
                ui.label(format!("{:.2}, {:.2}", n.x + 0.0, n.y + 0.0));
                ui.push_id(i, |ui| {
                    changed |= Num::new(&mut m.x).range(-1000.0, 1000.0).decimals(3).suffix("mm").named("x").show(ui).changed()
                });
                ui.push_id((i, "y"), |ui| {
                    changed |= Num::new(&mut m.y).range(-1000.0, 1000.0).decimals(3).suffix("mm").named("y").show(ui).changed()
                });
                ui.end_row();
            }
        });
    });
    ui.horizontal(|ui| {
        ui.label(tr("galvo-method", "Method"));
        changed |= ui.radio_value(&mut s.grid, false, tr("galvo-smooth", "Smooth (evens out measuring errors)")).changed();
        changed |= ui.radio_value(&mut s.grid, true, tr("galvo-grid", "Through every point")).changed();
    });
    if changed {
        s.result = None;
    }
    ui.separator();
    ui.strong(tr("galvo-step3", "3. Check and use"));
    if !used && !nominal.is_empty() && ui.button(tr("galvo-calc", "Calculate")).clicked() {
        s.result = Some(s.fit());
    }
    match &s.result {
        Some(Ok(c)) => {
            let r = &c.report;
            ui.label(format!(
                "{}: {:.3} mm, {}: {:.3} mm",
                tr("galvo-mean", "Mean error"),
                r.rms_before,
                tr("galvo-max", "largest"),
                r.max_before
            ));
            ui.label(format!(
                "{}: {:.3} mm, {}: {:.3} mm",
                tr("galvo-left", "Left at the crosses"),
                r.rms_after,
                tr("galvo-max", "largest"),
                r.max_after
            ));
            for w in &r.warnings {
                ui.colored_label(theme::WARN, localize(w));
            }
            ui.weak(tr(
                "galvo-calculated",
                "These values are calculated. Mark the pattern again with the correction and measure it before real work.",
            ));
        }
        Some(Err(e)) => {
            ui.colored_label(theme::DANGER, localize(e));
        }
        None => {}
    }
    let ready = !used && matches!(s.result, Some(Ok(_)));
    match show_buttons(ui, &[(tr("close", "Close"), true), (tr("galvo-use", "Use this correction"), ready)]) {
        Some(1) => {
            if let Some(Ok(c)) = s.result.take() {
                save(a, Some(&c));
                a.toast(Level::Info, tr("galvo-saved", "The correction is used for every new preview and job of this device."));
            }
            true
        }
        Some(_) => false,
        None => keep,
    }
}
