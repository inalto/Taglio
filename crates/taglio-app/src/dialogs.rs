//! Modal dialogs. A dialog is taken out of the application while it draws, so it can change it.
use crate::app::{After, App, Level, clock};
use crate::field::Num;
use crate::i18n::tr;
use crate::theme;
use eframe::egui::{self, RichText, Ui};
use std::borrow::Cow;
use std::path::PathBuf;
use std::result::Result;
use std::sync::Arc;
use taglio_device::session::SettingChange;
use taglio_document::editor::OrphanPolicy;
use taglio_document::geometry::boolean::{self, Join};
use taglio_document::geometry::nest::{NestParams, nest};
use taglio_document::geometry::{Affine, PathData, Point, Rect, hygiene, warp};
use taglio_document::plan::{ControllerJob, Severity, ToolpathPlan};
use taglio_document::*;
use taglio_production::{generators as pg, shapes as ps};

type Text = Cow<'static, str>;
pub enum Value {
    Num { v: f64, min: f64, max: f64, length: bool, suffix: &'static str },
    Bool(bool),
    Choice(usize, Vec<Text>),
}
pub struct Form {
    title: Text,
    hint: Text,
    fields: Vec<(Text, Value)>,
    apply: fn(&mut App, &Vals),
}
/// Values of a form by position.
pub struct Vals(Vec<f64>);
impl Vals {
    fn n(&self, i: usize) -> f64 {
        self.0[i]
    }
    fn b(&self, i: usize) -> bool {
        self.0[i] != 0.0
    }
    fn u(&self, i: usize) -> u32 {
        self.0[i].round().max(0.0) as u32
    }
}
pub enum Dialog {
    Form(Form),
    Unsaved(After),
    QuitWhileRunning,
    Recovery(Option<Vec<taglio_io::native::Recoverable>>),
    Welcome,
    Notes,
    Missing,
    Report {
        title: String,
        report: taglio_io::ConversionReport,
    },
    Problems,
    Start {
        plan: Arc<ToolpathPlan>,
        job: Box<ControllerJob>,
        file: Option<String>,
    },
    DeleteFile(String),
    WriteSettings(Vec<SettingChange>),
    DeleteOperation(OperationId),
    Print(PrintSetup),
    Trace(TraceState),
    ShapeMaker(Maker),
    Generator(Generator),
    Galvo(crate::galvo::Setup),
    Devices,
    Settings(usize),
    Support(crate::settings::SupportDialog),
    About,
    Update,
    /// Text in simple Markdown.
    Doc(&'static str),
}
impl Dialog {
    pub fn closes_with_escape(&self) -> bool {
        !matches!(self, Self::QuitWhileRunning | Self::Start { .. })
    }
}
pub fn show_buttons(ui: &mut Ui, labels: &[(Text, bool)]) -> Option<usize> {
    buttons(ui, labels)
}
pub fn show(a: &mut App) {
    let Some(mut d) = a.dialog.take() else { return };
    let ctx = a.ctx.clone();
    let wide = matches!(
        d,
        Dialog::Doc(_)
            | Dialog::Devices
            | Dialog::Settings(_)
            | Dialog::Generator(_)
            | Dialog::Galvo(_)
            | Dialog::Trace(_)
            | Dialog::Support(_)
    );
    let r = egui::Modal::new(egui::Id::unique("dialog")).show(&ctx, |ui| {
        let max = ctx.content_rect().size() - egui::vec2(60.0, 80.0);
        ui.set_width(if wide { max.x.min(860.0) } else { max.x.min(460.0) });
        // Otherwise the height of the dialog shown before would limit this one and hide its buttons.
        ui.set_max_height(max.y);
        egui::ScrollArea::vertical().max_height(max.y).auto_shrink([false, true]).show(ui, |ui| body(&mut d, a, ui)).inner
    });
    let keep = r.inner
        && !(r.should_close()
            && d.closes_with_escape()
            && matches!(d, Dialog::Doc(_) | Dialog::About | Dialog::Update | Dialog::Report { .. } | Dialog::Problems));
    if keep && a.dialog.is_none() {
        a.dialog = Some(d);
    }
}
fn heading(ui: &mut Ui, t: impl Into<String>) {
    ui.label(RichText::new(t).size(18.0).strong());
    ui.add_space(4.0);
}
/// Buttons at the end of the line, the main one last. Returns the index pressed.
fn buttons(ui: &mut Ui, labels: &[(Text, bool)]) -> Option<usize> {
    let mut hit = None;
    ui.add_space(8.0);
    // One row, not the rest of the dialog.
    let row = egui::vec2(ui.available_width(), ui.spacing().interact_size.y);
    ui.allocate_ui_with_layout(row, crate::i18n::row_end(), |ui| {
        for (i, (l, on)) in labels.iter().enumerate().rev() {
            let main = i + 1 == labels.len() && labels.len() > 1;
            let b = if main {
                egui::Button::new(RichText::new(l.clone()).color(egui::Color32::WHITE)).fill(theme::EMBER.gamma_multiply(if *on {
                    1.0
                } else {
                    0.4
                }))
            } else {
                egui::Button::new(l.clone())
            };
            if ui.add_enabled(*on, b).clicked() {
                hit = Some(i);
            }
        }
    });
    hit
}
fn cancel() -> (Text, bool) {
    (tr("cancel", "Cancel"), true)
}
/// Draw and return whether the dialog stays open.
fn body(d: &mut Dialog, a: &mut App, ui: &mut Ui) -> bool {
    match d {
        Dialog::Form(f) => form(f, a, ui),
        Dialog::Unsaved(next) => {
            heading(ui, tr("unsaved-title", "Save your changes?"));
            ui.label(tr("unsaved-text", "This project has changes that are not saved."));
            match buttons(ui, &[cancel(), (tr("discard", "Discard changes"), true), (tr("save", "Save"), true)]) {
                Some(2) => a.save(false, Some(next.clone())),
                Some(1) => a.proceed(next.clone()),
                Some(_) => {}
                None => return true,
            }
            false
        }
        Dialog::QuitWhileRunning => {
            heading(ui, tr("quit-running-title", "A job is running"));
            ui.label(tr("quit-running", "Quitting stops the job. The workpiece will not be finished."));
            match buttons(ui, &[(tr("stay", "Keep running"), true), (tr("stop-quit", "Stop and quit"), true)]) {
                Some(1) => {
                    crate::machine::stop(a);
                    a.quitting = true;
                    a.ctx.send_viewport_cmd(egui::ViewportCommand::Close);
                    false
                }
                Some(_) => false,
                None => true,
            }
        }
        Dialog::Recovery(list) => recovery(list, a, ui),
        Dialog::Update => {
            heading(ui, tr("set-updates", "Updates"));
            crate::update::details(a, ui);
            buttons(ui, &[(tr("update-later", "Later"), true)]).is_none()
        }
        Dialog::Welcome => {
            heading(ui, tr("welcome", "Welcome to Taglio"));
            ui.label(tr("welcome-text", "Choose how you want to begin. You can change everything later under Laser > Devices."));
            ui.add_space(8.0);
            let mut keep = true;
            if ui.button(tr("welcome-find", "Set up my laser")).clicked() {
                a.dialog = Some(Dialog::Devices);
                keep = false;
            }
            if ui
                .button(tr("welcome-sim", "Try it with the simulator"))
                .on_hover_text(tr("welcome-sim-hint", "A virtual GRBL machine. Nothing is sent to real hardware."))
                .clicked()
            {
                crate::settings::add_simulator(a);
                keep = false;
            }
            if ui.button(tr("welcome-design", "Only design for now")).clicked() {
                keep = false;
            }
            keep
        }
        Dialog::Notes => notes(a, ui),
        Dialog::Missing => missing(a, ui),
        Dialog::Report { title, report } => {
            heading(ui, title.clone());
            let parts: Vec<String> = report.counts.iter().map(|(k, v)| format!("{v} {k}")).collect();
            ui.label(format!("{}: {}", report.format, if parts.is_empty() { "—".into() } else { parts.join(", ") }));
            if report.warnings.is_empty() {
                ui.colored_label(theme::SAFE, tr("no-losses", "Everything was carried over."));
            } else {
                ui.colored_label(theme::WARN, tr("losses", "Some things could not be carried over exactly:"));
                for w in &report.warnings {
                    ui.label(format!("• {w}"));
                }
            }
            buttons(ui, &[(tr("ok", "OK"), true)]).is_none()
        }
        Dialog::Problems => {
            heading(ui, tr("problems", "The job cannot be made yet"));
            if let Some(p) = a.plan.clone() {
                diagnostics(a, ui, &p, Severity::Info);
            }
            buttons(ui, &[(tr("ok", "OK"), true)]).is_none()
        }
        Dialog::Start { plan, job, file } => start(plan, job, file, a, ui),
        Dialog::DeleteFile(name) => {
            heading(ui, tr("delete-file", "Delete file on the machine?"));
            ui.label(format!("{name}\n{}", tr("no-undo", "This cannot be undone.")));
            match buttons(ui, &[cancel(), (tr("delete", "Delete"), true)]) {
                Some(1) => {
                    crate::machine::command(a, taglio_device::session::Command::DeleteFile(name.clone()));
                    false
                }
                Some(_) => false,
                None => true,
            }
        }
        Dialog::WriteSettings(diff) => {
            heading(ui, tr("write-title", "Write settings to the machine?"));
            ui.label(tr("write-text", "Wrong values can damage the machine. The current settings are backed up first, and every value is read back afterwards. If the connection breaks, read the settings again and restore the backup from Laser > machine settings."));
            egui::Grid::new("diff").striped(true).show(ui, |ui| {
                for c in diff.iter() {
                    ui.monospace(format!("${}", c.id));
                    ui.label(&c.name);
                    ui.label(format!("{} → {}", c.from.as_deref().unwrap_or("?"), c.to));
                    ui.end_row();
                }
            });
            match buttons(ui, &[cancel(), (tr("write-now", "Back up and write"), true)]) {
                Some(1) => {
                    crate::machine::write_settings(a);
                    false
                }
                Some(_) => {
                    a.machine.restore = None;
                    false
                }
                None => true,
            }
        }
        Dialog::DeleteOperation(id) => {
            let n = a.editor.shapes_using(*id);
            heading(ui, tr("delete-op", "Delete operation"));
            ui.label(format!("{n} {}", tr("delete-op-text", "shapes use this operation. What should happen to them?")));
            let other = a.editor.project().operations.iter().find(|o| o.id != *id).map(|o| (o.id, o.name.clone()));
            let mut labels = vec![
                cancel(),
                (tr("delete-op-shapes", "Delete the shapes too"), true),
                (tr("delete-op-unassign", "Keep without operation"), true),
            ];
            if let Some(o) = &other {
                labels.push((format!("{} {}", tr("delete-op-move", "Move to"), o.1).into(), true));
            }
            let policy = match buttons(ui, &labels) {
                None => return true,
                Some(1) => OrphanPolicy::DeleteShapes,
                Some(2) => OrphanPolicy::Unassign,
                Some(3) => OrphanPolicy::MoveTo(other.map_or(*id, |o| o.0)),
                Some(_) => return false,
            };
            let id = *id;
            a.apply(|e| e.delete_operation(id, policy));
            a.current_op = a.editor.project().operations.first().map(|o| o.id);
            false
        }
        Dialog::Print(p) => print(p, a, ui),
        Dialog::Trace(t) => trace(t, a, ui),
        Dialog::ShapeMaker(m) => maker(m, a, ui),
        Dialog::Generator(g) => generator(g, a, ui),
        Dialog::Galvo(g) => crate::galvo::dialog(g, a, ui),
        Dialog::Devices => crate::settings::devices(a, ui),
        Dialog::Settings(tab) => crate::settings::settings(tab, a, ui),
        Dialog::Support(s) => crate::settings::support(s, a, ui),
        Dialog::Doc(t) => {
            crate::settings::markdown(ui, t);
            buttons(ui, &[(tr("close", "Close"), true)]).is_none()
        }
        Dialog::About => {
            heading(ui, "Taglio");
            ui.label(format!("{} {}", tr("version", "Version"), env!("CARGO_PKG_VERSION")));
            ui.label(tr("about-text", "Laser design and machine control. No device has been verified on real hardware yet; see the support matrix in the documentation."));
            if ui.link(tr("licences", "Licences of the components")).clicked() {
                a.dialog = Some(Dialog::Doc(crate::settings::LICENCES));
                return false;
            }
            buttons(ui, &[(tr("ok", "OK"), true)]).is_none()
        }
    }
}
fn form(f: &mut Form, a: &mut App, ui: &mut Ui) -> bool {
    heading(ui, f.title.clone());
    if !f.hint.is_empty() {
        ui.label(f.hint.clone());
    }
    let u = a.editor.project().units;
    egui::Grid::new("form").num_columns(2).spacing([12.0, 6.0]).show(ui, |ui| {
        for (l, v) in &mut f.fields {
            let lab = ui.label(l.clone());
            match v {
                Value::Num { v, min, max, length, suffix } => {
                    let n = Num::new(v).range(*min, *max).named(l);
                    if *length {
                        n.length(u).show(ui)
                    } else {
                        n.suffix(suffix).show(ui)
                    };
                }
                Value::Bool(b) => {
                    ui.checkbox(b, "").labelled_by(lab.id);
                }
                Value::Choice(i, o) => {
                    egui::ComboBox::from_id_salt(l.as_ref()).selected_text(o[*i].clone()).show_ui(ui, |ui| {
                        for (k, t) in o.iter().enumerate() {
                            ui.selectable_value(i, k, t.clone());
                        }
                    });
                }
            }
            ui.end_row();
        }
    });
    match buttons(ui, &[cancel(), (tr("apply", "Apply"), true)]) {
        Some(1) => {
            let v = Vals(
                f.fields
                    .iter()
                    .map(|f| match &f.1 {
                        Value::Num { v, .. } => *v,
                        Value::Bool(b) => f64::from(*b),
                        Value::Choice(i, _) => *i as f64,
                    })
                    .collect(),
            );
            (f.apply)(a, &v);
            false
        }
        Some(_) => false,
        None => true,
    }
}
fn len(key: &str, en: &'static str, v: f64, min: f64, max: f64) -> (Text, Value) {
    (tr(key, en), Value::Num { v, min, max, length: true, suffix: "" })
}
fn num(key: &str, en: &'static str, v: f64, min: f64, max: f64, suffix: &'static str) -> (Text, Value) {
    (tr(key, en), Value::Num { v, min, max, length: false, suffix })
}
fn flag(key: &str, en: &'static str, v: bool) -> (Text, Value) {
    (tr(key, en), Value::Bool(v))
}
fn make(key: &str, en: &'static str, hint: Text, fields: Vec<(Text, Value)>, apply: fn(&mut App, &Vals)) -> Dialog {
    Dialog::Form(Form { title: tr(key, en), hint, fields, apply })
}
pub fn offset_form() -> Dialog {
    let joins = Value::Choice(0, vec![tr("join-round", "Round"), tr("join-miter", "Sharp"), tr("join-bevel", "Bevelled")]);
    make(
        "offset-title",
        "Offset",
        tr("offset-hint", "Positive goes outward, negative inward."),
        vec![
            len("distance", "Distance", 2.0, -500.0, 500.0),
            (tr("corners", "Corners"), joins),
            flag("delete-source", "Delete original", false),
        ],
        |a, v| {
            let j = [Join::Round, Join::Miter, Join::Bevel][v.u(1) as usize];
            a.arrange(|e, r| e.offset(r, v.n(0), j, v.b(2)));
        },
    )
}
pub fn close_form() -> Dialog {
    make(
        "close-tolerance-title",
        "Close paths with tolerance",
        tr("close-hint", "Ends closer than this are connected."),
        vec![len("tolerance", "Tolerance", 1.0, 0.0, 100.0)],
        |a, v| {
            a.arrange(|e, r| e.convert_to_paths(r));
            if let Some(n) = a.apply(|e| e.edit_paths("Close paths", |p| Ok(hygiene::close_paths(p, Some(v.n(0)))))) {
                a.info(format!("{} {}", tr("closed", "Paths closed:"), n.iter().sum::<usize>()));
            }
        },
    )
}
pub fn simplify_form() -> Dialog {
    make(
        "simplify-title",
        "Smooth and simplify",
        tr("simplify-hint", "Removes nodes while staying within the tolerance."),
        vec![len("tolerance", "Tolerance", 0.05, 0.001, 5.0), flag("recover-arcs", "Recognise arcs and lines", true)],
        |a, v| {
            a.arrange(|e, r| e.convert_to_paths(r));
            a.apply(|e| {
                e.edit_paths("Simplify", |p| {
                    hygiene::simplify(p, v.n(0));
                    if v.b(1) {
                        hygiene::recover_arcs(p, v.n(0));
                    }
                    Ok(())
                })
            });
        },
    )
}
pub fn slots_form() -> Dialog {
    make(
        "slots-title",
        "Resize slots",
        tr("slots-hint", "Changes slots and fingers of one width to another, for a different material thickness."),
        vec![
            len("slot-from", "Current width", 3.0, 0.01, 200.0),
            len("slot-to", "New width", 3.2, 0.01, 200.0),
            len("tolerance", "Tolerance", 0.1, 0.001, 5.0),
        ],
        |a, v| {
            a.arrange(|e, r| e.convert_to_paths(r));
            let n = a.apply(|e| {
                e.edit_paths("Resize slots", |p| {
                    let (q, n) = boolean::resize_slots(p, v.n(0), v.n(1), v.n(2))?;
                    *p = q;
                    Ok(n)
                })
            });
            if let Some(n) = n {
                a.info(format!("{} {}", tr("slots-changed", "Slots changed:"), n.iter().sum::<usize>()));
            }
        },
    )
}
pub fn grid_form() -> Dialog {
    make(
        "grid-array-title",
        "Grid array",
        tr("array-hint", "The array stays editable in the shape properties."),
        vec![
            num("columns", "Columns", 3.0, 1.0, 1000.0, ""),
            num("rows", "Rows", 2.0, 1.0, 1000.0, ""),
            len("spacing-x", "Horizontal spacing", 5.0, -1000.0, 5000.0),
            len("spacing-y", "Vertical spacing", 5.0, -1000.0, 5000.0),
            flag("center-spacing", "Spacing between centres", false),
            num("variable-step", "Serial number step", 1.0, -1000.0, 1000.0, ""),
        ],
        |a, v| {
            let g = GridLayout {
                columns: v.u(0),
                rows: v.u(1),
                spacing_x: v.n(2),
                spacing_y: v.n(3),
                center_spacing: v.b(4),
                ..Default::default()
            };
            a.apply(|e| e.make_array(ArrayLayout::Grid(g), v.n(5) as i64));
        },
    )
}
pub fn circular_form(a: &App) -> Dialog {
    let c = a.scene.bounds(a.editor.selection().iter().copied()).map_or(Point::ZERO, |b| Point::new(b.center().x, b.y0 - b.height()));
    make(
        "circular-array-title",
        "Circular array",
        tr("array-hint", "The array stays editable in the shape properties."),
        vec![
            num("copies", "Copies", 6.0, 1.0, 1000.0, ""),
            len("center-x", "Centre X", c.x, -1e5, 1e5),
            len("center-y", "Centre Y", c.y, -1e5, 1e5),
            num("sweep", "Total angle", 360.0, -360.0, 360.0, "°"),
            flag("rotate-copies", "Rotate copies", true),
            num("variable-step", "Serial number step", 1.0, -1000.0, 1000.0, ""),
        ],
        |a, v| {
            a.apply(|e| {
                e.make_array(
                    ArrayLayout::Circular {
                        count: v.u(0),
                        center: Point::new(v.n(1), v.n(2)),
                        start_deg: 0.0,
                        sweep_deg: v.n(3),
                        rotate: v.b(4),
                    },
                    v.n(5) as i64,
                )
            });
        },
    )
}
pub fn along_form() -> Dialog {
    make(
        "copy-along-title",
        "Copy along path",
        tr("along-hint", "Copies the first selected shape along the last one."),
        vec![num("copies", "Copies", 8.0, 2.0, 5000.0, ""), flag("rotate-copies", "Rotate copies", true)],
        |a, v| {
            a.arrange(|e, r| e.copy_along_path(r, v.u(0), v.b(1)));
        },
    )
}
pub fn taper_form(a: &App) -> Dialog {
    let r = &a.editor.project().rotary;
    make(
        "taper-title",
        "Taper warp",
        tr("taper-hint", "Bends artwork so that it looks straight on a conical object."),
        vec![
            len("d-bottom", "Diameter at the bottom", r.object_diameter, 0.1, 5000.0),
            len("d-top", "Diameter at the top", r.taper_diameter.unwrap_or(r.object_diameter * 0.8), 0.1, 5000.0),
        ],
        |a, v| {
            let Some(b) = a.scene.bounds(a.editor.selection().iter().copied()) else { return };
            let (lo, hi) = (v.n(0), v.n(1));
            a.map_selection("Taper warp", |p| warp::taper(p, b, lo, hi, 0.5).map_err(|e| e.to_string()));
        },
    )
}
pub fn to_bitmap_form() -> Dialog {
    make(
        "to-bitmap-title",
        "Convert to image",
        "".into(),
        vec![
            num("dpi", "Resolution", 254.0, 10.0, 2540.0, "dpi"),
            flag("antialias", "Smooth edges", false),
            flag("delete-source", "Delete original", false),
        ],
        |a, v| {
            let mut path = PathData::default();
            for s in a.editor.selected() {
                match a.with_resolver(|r| arrange::world_path(r, s)) {
                    Ok(p) => path.contours.extend(p.contours),
                    Err(e) => return a.error(e.to_string()),
                }
            }
            let (dpi, aa, del) = (v.n(0), v.b(1), v.b(2));
            a.spawn(&tr("job-raster", "Converting to image"), "raster", move |rep| {
                let r = taglio_raster::rasterize_path(&path, dpi, aa, &mut |f| rep.tick("", f))
                    .and_then(|(s, b)| Ok((taglio_raster::encode_png(&s)?, b)));
                Box::new(move |a| {
                    if let Some((png, b)) = a.report(r) {
                        if del {
                            a.apply(|e| e.delete_selected());
                        }
                        add_image(
                            a,
                            Resource::new("artwork.png", None, png),
                            b,
                            ImageSettings { dither: Dither::Threshold, ..Default::default() },
                        );
                    }
                })
            });
        },
    )
}
fn add_image(a: &mut App, res: Resource, b: Rect, settings: ImageSettings) {
    let mut id = None;
    a.edit("Add image", |p, _| {
        id = Some(p.add_resource(res));
        Ok(())
    });
    if let Some(image) = id {
        a.add_shape(
            Shape::new(
                ShapeKind::Bitmap(BitmapShape { image, width: b.width(), height: b.height(), settings, mask: None, crop: None }),
                None,
            )
            .at(b.center().x, b.center().y),
        );
    }
}
pub fn nest_form(a: &App) -> Dialog {
    let (w, h) = a.editor.project().workspace;
    make(
        "nest-title",
        "Nest shapes",
        tr("nest-hint", "Packs the selected shapes closely. Runs on this computer; the same seed gives the same result."),
        vec![
            len("sheet-w", "Sheet width", w, 1.0, 10000.0),
            len("sheet-h", "Sheet height", h, 1.0, 10000.0),
            len("spacing", "Spacing", 2.0, 0.0, 100.0),
            (
                tr("rotations", "Rotations"),
                Value::Choice(
                    1,
                    vec![tr("rot-none", "None"), tr("rot-90", "Quarter turns"), tr("rot-45", "Eighth turns"), tr("rot-15", "Every 15°")],
                ),
            ),
            num("attempts", "Attempts", 12.0, 1.0, 500.0, ""),
            num("seed", "Seed", 1.0, 0.0, 1e9, ""),
        ],
        |a, v| {
            let ids: Vec<ShapeId> = a.editor.selected().iter().filter(|s| !s.locked).map(|s| s.id).collect();
            let mut parts = vec![];
            for id in &ids {
                let Some(s) = a.editor.project().find(*id) else { return };
                // Images are nested by their frame.
                let p = a
                    .with_resolver(|r| arrange::world_path(r, s))
                    .ok()
                    .or_else(|| a.scene.get(*id).and_then(|x| x.bounds).map(|b| PathData::rect(b, 0.0)));
                match p {
                    Some(p) => parts.push(p),
                    None => return a.error(format!("{} {}", s.label(), tr("no-outline", "has no outline"))),
                }
            }
            let step = [0.0, 90.0, 45.0, 15.0][v.u(3) as usize];
            let rotations = if step == 0.0 { vec![0.0] } else { (0..(360.0 / step) as u32).map(|k| k as f64 * step).collect() };
            let np = NestParams {
                sheet: Rect::new(0.0, 0.0, v.n(0), v.n(1)),
                spacing: v.n(2),
                rotations,
                attempts: v.u(4),
                seed: v.n(5) as u64,
            };
            let rev = a.editor.revision();
            a.spawn(&tr("job-nest", "Nesting"), "nest", move |rep| {
                let r = nest(&parts, &np, &mut |f| rep.tick("", f));
                Box::new(move |a| {
                    let Some(r) = a.report(r) else { return };
                    if a.editor.revision() != rev {
                        return a.toast(Level::Warn, tr("nest-changed", "The design changed while nesting; the result was not applied."));
                    }
                    let left = r.placements.iter().filter(|p| p.is_none()).count();
                    a.edit("Nest", |p, _| {
                        for (id, m) in ids.iter().zip(&r.placements) {
                            if let Some(m) = m {
                                let s = p.find_mut(*id)?;
                                s.transform = *m * s.transform;
                            }
                        }
                        Ok(())
                    });
                    a.toast(
                        if left > 0 { Level::Warn } else { Level::Info },
                        format!(
                            "{} {:.0} %{}",
                            tr("nest-used", "Sheet used:"),
                            r.used_fraction * 100.0,
                            if left > 0 {
                                format!("\n{left} {}", tr("nest-left", "shapes did not fit and stayed where they were"))
                            } else {
                                String::new()
                            }
                        ),
                    );
                })
            });
        },
    )
}
// ----- files
pub fn import(a: &mut App) {
    let infos: Vec<_> = taglio_io::registry().iter().map(|t| t.info()).collect();
    let all: Vec<&str> = infos.iter().filter(|i| i.read.is_available()).flat_map(|i| i.extensions.iter().copied()).chain(["stl"]).collect();
    let mut d = rfd::FileDialog::new().add_filter(tr("all-supported", "All supported files"), &all);
    for i in infos.iter().filter(|i| i.read.is_available()) {
        d = d.add_filter(i.name, i.extensions);
    }
    d = d.add_filter("STL", &["stl"]).add_filter(tr("all-files", "All files"), &["*"]);
    if let Some(p) = &a.prefs.paths.imports {
        d = d.set_directory(p);
    }
    for p in d.pick_files().unwrap_or_default() {
        a.prefs.paths.imports = p.parent().map(PathBuf::from);
        if p.extension().is_some_and(|e| e.eq_ignore_ascii_case("stl")) { import_model(a, p) } else { a.import(p, a.import_options()) }
    }
}
/// Meshes become a relief with depth-dependent power.
pub fn import_model(a: &mut App, path: PathBuf) {
    let Some(bytes) = a.report(std::fs::read(&path).map_err(|e| format!("{}: {e}", path.display()))) else { return };
    let r = taglio_raster::parse_stl(&bytes);
    let Some(mesh) = a.report(r) else { return };
    let size: [f64; 2] = std::array::from_fn(|k| {
        let (lo, hi) = mesh.triangles.iter().flatten().fold((f32::MAX, f32::MIN), |(lo, hi), v| (lo.min(v[k]), hi.max(v[k])));
        f64::from(hi - lo)
    });
    let c = a.editor.project().workspace_rect().center();
    let mut id = None;
    a.edit("Import relief", |p, _| {
        id = Some(p.add_resource(Resource::new(
            path.file_name().unwrap_or_default().to_string_lossy(),
            Some(path.display().to_string()),
            bytes,
        )));
        Ok(())
    });
    if let Some(source) = id {
        let m = ModelShape {
            source,
            width: size[0].max(0.1),
            height: size[1].max(0.1),
            settings: ImageSettings { dither: Dither::Grayscale, ..Default::default() },
            rotation: [0.0; 3],
            show_wireframe: false,
        };
        a.add_shape(Shape::new(ShapeKind::Model(m), None).at(c.x, c.y));
    }
}
pub fn export(a: &mut App) {
    let infos: Vec<_> = taglio_io::registry().iter().map(|t| t.info()).filter(|i| i.write.is_available() && i.id != "native").collect();
    let mut d = rfd::FileDialog::new().set_file_name(format!("{}.svg", crate::app::file_stem(a.file.as_deref())));
    let first = |i: &&taglio_io::FormatInfo| i.extensions.contains(&"svg");
    for i in infos.iter().filter(first).chain(infos.iter().filter(|i| !first(i))) {
        d = d.add_filter(i.name, i.extensions);
    }
    if let Some(p) = &a.prefs.paths.exports {
        d = d.set_directory(p);
    }
    let Some(path) = d.save_file() else { return };
    a.prefs.paths.exports = path.parent().map(PathBuf::from);
    let (p, text, now) = (a.editor.project().clone(), a.text.clone(), a.now());
    let only = (!a.editor.selection().is_empty()).then(|| a.editor.selection().iter().copied().collect());
    let tolerance = a.prefs.editing.curve_tolerance;
    a.spawn(&tr("job-export", "Exporting"), "export", move |rep| {
        let o = taglio_io::ExportOptions { only, tolerance, ..Default::default() };
        let r = taglio_io::export(&path, &p, &taglio_document::resolve::Resolver::new(&*text, &p, &now), &o, &mut |f| rep.tick("", f));
        Box::new(move |a| {
            if let Some(report) = a.report(r) {
                a.dialog = Some(Dialog::Report { title: format!("{} {}", tr("exported", "Written:"), path.display()), report });
            }
        })
    });
}
/// The bitmap exactly as it would be engraved: resampled to the line interval, dithered and masked.
pub fn export_image(a: &mut App) {
    let p = a.editor.project().clone();
    let Some(s) = a.editor.selected().first().map(|s| (*s).clone()) else { return };
    let ShapeKind::Bitmap(b) = s.kind.clone() else { return };
    let interval = s
        .operation
        .and_then(|o| p.operation(o))
        .and_then(|o| o.layers.iter().find(|l| l.mode == ProcessMode::Image))
        .map_or(0.1, |l| l.fill.interval.0);
    let Some(res) = p.resources.get(&b.image).cloned() else { return };
    let [c0, c1, c2, c3, ..] = s.transform.as_coeffs();
    let (w, h) = (b.width * c0.hypot(c1), b.height * c2.hypot(c3));
    let Some(path) = rfd::FileDialog::new().set_file_name("processed.png").add_filter("PNG", &["png"]).save_file() else { return };
    a.spawn(&tr("job-export", "Exporting"), "export", move |rep| {
        let r = (|| {
            let n = |l: f64| ((l / interval).round() as usize).max(1);
            let mut s = taglio_raster::render_bitmap(&res.bytes, &b.settings, w, h, n(w), n(h), &mut |f| rep.tick("", f))?;
            taglio_raster::apply_mask(&mut s, Rect::from_center_size(Point::ZERO, (b.width, b.height)), b.mask.as_ref(), b.crop.as_ref())?;
            taglio_raster::encode_png(&s)
        })()
        .map_err(|e| e.to_string())
        .and_then(|png| std::fs::write(&path, png).map_err(|e| e.to_string()));
        Box::new(move |a| {
            if a.report(r).is_some() {
                a.info(format!("{} {}", tr("exported", "Written:"), path.display()));
            }
        })
    });
}
fn selected_bitmap(a: &App) -> Option<(ShapeId, BitmapShape, Resource)> {
    let s = *a.editor.selected().first()?;
    let ShapeKind::Bitmap(b) = &s.kind else { return None };
    Some((s.id, b.clone(), a.editor.project().resources.get(&b.image)?.clone()))
}
pub fn refresh_image(a: &mut App) {
    let Some((id, b, r)) = selected_bitmap(a) else { return };
    let Some(path) = r.source_path.clone() else { return a.info(tr("no-source", "This image was not loaded from a file")) };
    let Some(bytes) = a.report(std::fs::read(&path).map_err(|e| format!("{path}: {e}"))) else { return };
    let new = Resource::new(r.name.clone(), Some(path), bytes);
    if new.sha256 == r.sha256 {
        return a.info(tr("unchanged", "The file has not changed"));
    }
    set_image(a, id, new, b.width, b.height);
}
fn set_image(a: &mut App, id: ShapeId, new: Resource, w: f64, h: f64) {
    if a.report(taglio_raster::inspect(&new.bytes)).is_none() {
        return;
    }
    a.edit("Replace image", |p, _| {
        let image = p.add_resource(new);
        if let ShapeKind::Bitmap(b) = &mut p.find_mut(id)?.kind {
            (b.image, b.width, b.height) = (image, w, h);
        }
        Ok(())
    });
}
pub fn replace_image(a: &mut App, fit: bool) {
    let Some((id, b, _)) = selected_bitmap(a) else { return };
    let Some(path) =
        rfd::FileDialog::new().add_filter(tr("images", "Images"), &["png", "jpg", "jpeg", "bmp", "gif", "tif", "tiff", "webp"]).pick_file()
    else {
        return;
    };
    let Some(bytes) = a.report(std::fs::read(&path).map_err(|e| e.to_string())) else { return };
    let Some(info) = a.report(taglio_raster::inspect(&bytes)) else { return };
    // Without fitting the resolution stays, with fitting the height of the frame does.
    let ratio = info.width as f64 / info.height.max(1) as f64;
    let (w, h) = if fit {
        if b.width / b.height > ratio { (b.height * ratio, b.height) } else { (b.width, b.width / ratio) }
    } else {
        (b.width, b.width / ratio)
    };
    set_image(a, id, Resource::new(path.file_name().unwrap_or_default().to_string_lossy(), Some(path.display().to_string()), bytes), w, h);
}
fn missing(a: &mut App, ui: &mut Ui) -> bool {
    heading(ui, tr("missing", "Missing files"));
    ui.label(tr("missing-text", "Some images are not contained in the project or are damaged. Choose the files again."));
    let list: Vec<_> =
        a.editor.project().missing_resources().into_iter().map(|(i, r)| (i, r.name.clone(), r.source_path.clone())).collect();
    for (id, name, path) in &list {
        ui.horizontal(|ui| {
            ui.label(name).on_hover_text(path.as_deref().unwrap_or(""));
            if ui.button(tr("relink", "Choose file…")).clicked()
                && let Some(p) = rfd::FileDialog::new().pick_file()
                && let Some(bytes) = a.report(std::fs::read(p).map_err(|e| e.to_string()))
            {
                let mut same = true;
                let ok = a.edit("Relink", |p, _| {
                    same = taglio_io::native::relink(p, *id, bytes).map_err(|e| DocumentError::Invalid(e.to_string()))?;
                    Ok(())
                });
                if ok && !same {
                    a.toast(Level::Warn, tr("relink-other", "The content differs from the original file."));
                }
            }
        });
    }
    !list.is_empty() && buttons(ui, &[(tr("later", "Later"), true)]).is_none()
}
fn recovery(list: &mut Option<Vec<taglio_io::native::Recoverable>>, a: &mut App, ui: &mut Ui) -> bool {
    heading(ui, tr("recovery", "Recovery copies"));
    ui.label(tr("recovery-text", "Taglio saves copies of unsaved work. Opening one never changes your original file."));
    let l = list.get_or_insert_with(|| a.recoverable().unwrap_or_default());
    if l.is_empty() {
        ui.weak(tr("recovery-none", "There are no recovery copies"));
    }
    let (mut open, mut gone) = (None, None);
    egui::Grid::new("rec").striped(true).num_columns(4).show(ui, |ui| {
        for (i, r) in l.iter().enumerate() {
            let t = chrono::DateTime::from_timestamp_millis(r.saved_at_ms as i64)
                .map(|t| t.with_timezone(&chrono::Local).format("%Y-%m-%d %H:%M").to_string())
                .unwrap_or_default();
            ui.label(t);
            let name = r
                .original
                .as_ref()
                .and_then(|p| p.file_name())
                .map(|n| n.to_string_lossy().into_owned())
                .unwrap_or_else(|| if r.name.is_empty() { tr("untitled", "Untitled").into_owned() } else { r.name.clone() });
            ui.label(name).on_hover_text(r.original.as_ref().map(|p| p.display().to_string()).unwrap_or_default());
            if ui.button(tr("restore", "Open")).clicked() {
                open = Some(i);
            }
            if ui.button(tr("delete", "Delete")).clicked() {
                gone = Some(i);
            }
            ui.end_row();
        }
    });
    if let Some(i) = gone {
        let r = a.autosave().remove(&l[i].path);
        if a.report(r).is_some() {
            l.remove(i);
        }
    }
    if let Some(i) = open {
        let r = taglio_io::native::load(&l[i].path);
        if let Some(p) = a.report(r) {
            a.replace(p.project, l[i].original.clone());
            a.editor.mark_unsaved();
            a.info(tr("recovered", "Recovery copy opened. Save it to keep it."));
            return false;
        }
    }
    buttons(ui, &[(tr("close", "Close"), true)]).is_none()
}
fn notes(a: &mut App, ui: &mut Ui) -> bool {
    heading(ui, tr("notes-title", "Notes and checklist"));
    let p = a.editor.project().clone();
    let (mut text, mut show) = (p.notes.clone(), p.show_notes_on_open);
    ui.add(egui::TextEdit::multiline(&mut text).desired_rows(8).desired_width(f32::INFINITY));
    ui.checkbox(&mut show, tr("notes-on-open", "Show when the project is opened"));
    if text != p.notes || show != p.show_notes_on_open {
        a.edit_key("Notes", "notes", |p, _| {
            p.notes = text;
            p.show_notes_on_open = show;
            Ok(())
        });
    }
    ui.separator();
    ui.strong(tr("checklist", "Checklist before each job"));
    let mut items = p.checklist.clone();
    let mut gone = None;
    for (i, c) in items.iter_mut().enumerate() {
        ui.horizontal(|ui| {
            ui.checkbox(&mut c.required, tr("required", "Required"));
            ui.add(egui::TextEdit::singleline(&mut c.text).desired_width(250.0));
            if ui.button("×").clicked() {
                gone = Some(i);
            }
        });
    }
    if let Some(i) = gone {
        items.remove(i);
    }
    if ui.button(tr("add", "Add")).clicked() {
        items.push(ChecklistItem { text: String::new(), required: true });
    }
    if items != p.checklist {
        a.edit_key("Checklist", "checklist", |p, _| {
            p.checklist = items;
            Ok(())
        });
    }
    buttons(ui, &[(tr("close", "Close"), true)]).is_none()
}
/// List plan diagnostics; a click selects the shape.
pub fn diagnostics(a: &mut App, ui: &mut Ui, p: &ToolpathPlan, min: Severity) {
    for d in p.diagnostics.iter().filter(|d| d.severity >= min) {
        let (c, icon) = match d.severity {
            Severity::Error => (theme::DANGER, "✖"),
            Severity::Warning => (theme::WARN, "⚠"),
            Severity::Info => (ui.visuals().weak_text_color(), "ℹ"),
        };
        ui.horizontal_wrapped(|ui| {
            ui.colored_label(c, icon);
            let r = ui
                .add(egui::Label::new(crate::messages::localize(&d.message)).sense(egui::Sense::click()))
                .on_hover_text(crate::messages::localize(&d.remedy));
            if r.clicked()
                && let Some(s) = d.shape
            {
                // Children select their top-level shape.
                let top = a
                    .editor
                    .project()
                    .shapes
                    .iter()
                    .find(|t| {
                        let mut hit = false;
                        t.walk(&mut |x| hit |= x.id == s);
                        hit
                    })
                    .map(|t| t.id);
                a.editor.select(top.into_iter().collect());
            }
        });
        if !d.remedy.is_empty() {
            ui.weak(format!("    {}", crate::messages::localize(&d.remedy)));
        }
    }
}
fn start(plan: &Arc<ToolpathPlan>, job: &ControllerJob, file: &Option<String>, a: &mut App, ui: &mut Ui) -> bool {
    heading(ui, tr("start-title", "Start the job?"));
    if a.machine.is_simulator() {
        ui.label(RichText::new(taglio_device::SIMULATOR_LABEL).color(theme::SIM).strong().size(16.0));
    } else {
        ui.colored_label(
            theme::DANGER,
            tr(
                "start-warning",
                "The laser will switch on. Never leave a running machine alone, wear eye protection and keep an extinguisher ready.",
            ),
        );
    }
    let u = a.editor.project().units;
    egui::Grid::new("sum").num_columns(2).show(ui, |ui| {
        ui.label(tr("device", "Device"));
        ui.label(a.device().name);
        ui.end_row();
        if let Some(f) = file {
            ui.label(tr("file", "File"));
            ui.label(f);
            ui.end_row();
        }
        ui.label(tr("estimate", "Estimated time"));
        ui.label(format!("≈ {}", crate::preview::time(plan.stats.total_s())));
        ui.end_row();
        if let Some(b) = plan.bounds {
            ui.label(tr("area", "Area"));
            ui.label(format!(
                "X {:.1} – {:.1}, Y {:.1} – {:.1} {}{}",
                u.from_mm(b.x0),
                u.from_mm(b.x1),
                u.from_mm(b.y0),
                u.from_mm(b.y1),
                u.suffix(),
                if plan.relative { format!(" ({})", tr("relative", "from the job origin")) } else { String::new() }
            ));
            ui.end_row();
        }
        ui.label(tr("peak-power", "Highest power"));
        ui.label(format!("{:.1} %", f64::from(taglio_production::rotary::peak_power(plan)) / 100.0));
        ui.end_row();
    });
    diagnostics(a, ui, plan, Severity::Warning);
    for n in &job.notes {
        ui.weak(format!("• {n}"));
    }
    let items: Vec<_> = a.checklist.items().map(|(i, t)| (i.text.clone(), i.required, t)).collect();
    for (i, (t, req, mut on)) in items.into_iter().enumerate() {
        if ui.checkbox(&mut on, if req { format!("{t} *") } else { t }).changed() {
            a.checklist.tick(i, on);
        }
    }
    let ready = a.checklist.is_ready();
    if !ready {
        ui.colored_label(theme::WARN, tr("checklist-open", "Complete the required points (*) first."));
    }
    match buttons(ui, &[cancel(), (tr("start-now", "Start now"), ready)]) {
        Some(1) => {
            if a.editor.project().repeat.enabled && file.is_none() {
                crate::production::start(a, plan.clone(), job.clone());
            } else {
                crate::machine::start(a, plan, job.clone(), file.clone());
            }
            false
        }
        Some(_) => false,
        None => true,
    }
}
// ----- printing
#[derive(Clone)]
pub struct PrintSetup {
    black: bool,
    scale: f64,
    fit: bool,
    page: usize,
    landscape: bool,
    margin: f64,
}
impl Default for PrintSetup {
    fn default() -> Self {
        Self { black: true, scale: 100.0, fit: false, page: 0, landscape: false, margin: 10.0 }
    }
}
const PAGES: [(&str, f64, f64); 6] = [
    ("A4", 210.0, 297.0),
    ("A3", 297.0, 420.0),
    ("A5", 148.0, 210.0),
    ("Letter", 215.9, 279.4),
    ("Legal", 215.9, 355.6),
    ("A2", 420.0, 594.0),
];
/// The page as its own project, so that printing uses the tested PDF writer.
pub fn print_project(p: &Project, bounds: Rect, s: &PrintSetup) -> Result<Project, String> {
    let (_, mut w, mut h) = PAGES[s.page];
    if s.landscape {
        (w, h) = (h, w);
    }
    let (iw, ih) = (w - 2.0 * s.margin, h - 2.0 * s.margin);
    let k = if s.fit { (iw / bounds.width().max(1e-6)).min(ih / bounds.height().max(1e-6)) } else { s.scale / 100.0 };
    if !s.fit && (bounds.width() * k > iw + 0.01 || bounds.height() * k > ih + 0.01) {
        return Err(tr("print-too-big", "The design does not fit on the page. Choose a larger page or fit it to the page.").into_owned());
    }
    let mut q = p.clone();
    q.workspace = (w, h);
    let m = Affine::translate((w / 2.0, h / 2.0)) * Affine::scale(k) * Affine::translate(-bounds.center().to_vec2());
    for x in &mut q.shapes {
        let x = Arc::make_mut(x);
        x.transform = m * x.transform;
    }
    if s.black {
        q.operations.iter_mut().for_each(|o| o.color = [0, 0, 0]);
    }
    Ok(q)
}
fn print(s: &mut PrintSetup, a: &mut App, ui: &mut Ui) -> bool {
    heading(ui, tr("print-title", "Print"));
    egui::Grid::new("print").num_columns(2).show(ui, |ui| {
        ui.label(tr("page", "Page"));
        egui::ComboBox::from_id_salt("page").selected_text(PAGES[s.page].0).show_ui(ui, |ui| {
            for (i, p) in PAGES.iter().enumerate() {
                ui.selectable_value(&mut s.page, i, p.0);
            }
        });
        ui.end_row();
        ui.label(tr("landscape", "Landscape"));
        ui.checkbox(&mut s.landscape, "");
        ui.end_row();
        ui.label(tr("margin", "Margin"));
        Num::new(&mut s.margin).range(0.0, 60.0).suffix("mm").show(ui);
        ui.end_row();
        ui.label(tr("fit-page", "Fit to page"));
        ui.checkbox(&mut s.fit, "");
        ui.end_row();
        if !s.fit {
            ui.label(tr("scale", "Scale"));
            Num::new(&mut s.scale).range(1.0, 1000.0).suffix("%").show(ui);
            ui.end_row();
        }
        ui.label(tr("print-black", "Only black"));
        ui.checkbox(&mut s.black, "");
        ui.end_row();
    });
    ui.weak(tr("print-how", "Taglio makes a PDF of the page and hands it to the print system of this computer."));
    let hit = buttons(ui, &[cancel(), (tr("save-pdf", "Save PDF…"), true), (tr("print-title", "Print"), true)]);
    let Some(i) = hit else { return true };
    if i == 0 {
        return false;
    }
    let bounds = a.scene.bounds(a.editor.project().shapes.iter().map(|s| s.id)).unwrap_or(Rect::ZERO);
    let Some(q) = a.report(print_project(a.editor.project(), bounds, s)) else { return true };
    let path = if i == 1 {
        let Some(p) = rfd::FileDialog::new().set_file_name("print.pdf").add_filter("PDF", &["pdf"]).save_file() else { return true };
        p
    } else {
        let dir = a.dirs.cache.clone();
        let r = std::fs::create_dir_all(&dir);
        a.report(r);
        dir.join("print.pdf")
    };
    let now = a.now();
    let r = taglio_io::export(&path, &q, &taglio_document::resolve::Resolver::new(&*a.text, &q, &now), &Default::default(), &mut |_| true);
    if a.report(r).is_some() {
        if i == 2 {
            let r = send_to_printer(&path);
            if a.report(r).is_some() {
                a.info(tr("print-sent", "The page was handed to the print system."));
            }
        } else {
            a.info(format!("{} {}", tr("exported", "Written:"), path.display()));
        }
    }
    false
}
fn send_to_printer(pdf: &std::path::Path) -> Result<(), String> {
    let mut c = if cfg!(windows) {
        let mut c = std::process::Command::new("powershell");
        // The path is passed as data in an environment variable, never as script text.
        c.args([
            "-NoProfile",
            "-NonInteractive",
            "-Command",
            "Start-Process -FilePath $env:TAGLIO_PRINT_FILE -Verb Print -ErrorAction Stop",
        ])
        .env("TAGLIO_PRINT_FILE", pdf);
        c
    } else {
        let mut c = std::process::Command::new("lp");
        c.arg("--").arg(pdf);
        c
    };
    let o = c.output().map_err(|e| {
        format!("{}: {e}", tr("print-failed", "The print system could not be reached. Save the PDF and print it from another program"))
    })?;
    if o.status.success() {
        Ok(())
    } else {
        Err(format!(
            "{}\n{}",
            tr("print-failed", "The print system could not be reached. Save the PDF and print it from another program"),
            String::from_utf8_lossy(&o.stderr).lines().next().unwrap_or("")
        ))
    }
}
// ----- tracing
/// The settings a result belongs to, and the result.
type Traced = (String, Result<Arc<PathData>, String>);
#[derive(Default)]
pub struct TraceState {
    s: taglio_raster::TraceSettings,
    center: bool,
    delete: bool,
    gray: Option<Arc<taglio_raster::Gray>>,
    result: Option<Traced>,
    pending: Option<String>,
    rx: Option<std::sync::mpsc::Receiver<Traced>>,
    cancel: Arc<std::sync::atomic::AtomicBool>,
}
fn trace(t: &mut TraceState, a: &mut App, ui: &mut Ui) -> bool {
    use std::sync::atomic::Ordering;
    heading(ui, tr("trace-title", "Trace image"));
    let Some((id, b, res)) = selected_bitmap(a) else { return false };
    if t.gray.is_none() {
        match a.report(taglio_raster::decode(&res.bytes).and_then(|d| d.to_gray(&ImageSettings::default()))) {
            Some(g) => t.gray = Some(Arc::new(g)),
            None => return false,
        }
    }
    ui.columns(2, |c| {
        let ui = &mut c[0];
        egui::Grid::new("trace").num_columns(2).show(ui, |ui| {
            ui.label(tr("trace-low", "Dark limit"));
            ui.add(egui::Slider::new(&mut t.s.low, 0..=255));
            ui.end_row();
            ui.label(tr("trace-high", "Light limit"));
            ui.add(egui::Slider::new(&mut t.s.high, 0..=255));
            ui.end_row();
            ui.label(tr("trace-speckle", "Ignore smaller than"));
            Num::new(&mut t.s.speckle_px).range(0.0, 1e6).suffix("px").show(ui);
            ui.end_row();
            ui.label(tr("trace-smooth", "Smoothness"));
            ui.add(egui::Slider::new(&mut t.s.smoothness, 0.0..=1.0));
            ui.end_row();
            ui.label(tr("trace-corner", "Corner angle"));
            Num::new(&mut t.s.corner).range(0.0, 180.0).suffix("°").show(ui);
            ui.end_row();
            ui.label(tr("trace-tolerance", "Precision"));
            Num::new(&mut t.s.tolerance).range(0.01, 10.0).suffix("px").show(ui);
            ui.end_row();
            ui.label(tr("trace-center", "Centre lines"));
            ui.checkbox(&mut t.center, "");
            ui.end_row();
            ui.label(tr("trace-delete", "Delete image"));
            ui.checkbox(&mut t.delete, "");
            ui.end_row();
        });
        let ui = &mut c[1];
        let (r, p) = ui.allocate_painter(egui::vec2(ui.available_width(), 300.0), egui::Sense::hover());
        p.rect_filled(r.rect, 4.0, egui::Color32::WHITE);
        if let Some((_, Ok(path))) = &t.result {
            let k = ((r.rect.width() - 12.0) as f64 / b.width).min((r.rect.height() - 12.0) as f64 / b.height);
            let o = r.rect.center();
            for l in path.flatten(0.5 / k) {
                let pts: Vec<_> = l.pts.iter().map(|q| o + egui::vec2((q.x * k) as f32, (-q.y * k) as f32)).collect();
                let st = egui::Stroke::new(1.0, egui::Color32::BLACK);
                p.add(if l.closed { egui::Shape::closed_line(pts, st) } else { egui::Shape::line(pts, st) });
            }
        }
        match &t.result {
            Some((_, Ok(p))) => {
                ui.weak(format!(
                    "{} {}, {} {}",
                    p.contours.len(),
                    tr("contours", "contours"),
                    p.contours.iter().map(|c| c.nodes.len()).sum::<usize>(),
                    tr("nodes", "nodes")
                ));
            }
            Some((_, Err(e))) => {
                ui.colored_label(theme::DANGER, e);
            }
            None => {
                ui.spinner();
            }
        }
    });
    // Newest settings win; an outdated run is cancelled.
    if let Some(r) = t.rx.as_ref().and_then(|r| r.try_recv().ok()) {
        if t.pending.as_ref() == Some(&r.0) {
            t.pending = None;
        }
        t.result = Some(r);
    }
    let key = format!("{:?}{}", t.s, t.center);
    if t.result.as_ref().map(|r| &r.0) != Some(&key)
        && t.pending.as_ref() != Some(&key)
        && let Some(g) = t.gray.clone()
    {
        t.cancel.store(true, Ordering::Relaxed);
        t.cancel = Default::default();
        let (tx, rx) = std::sync::mpsc::channel();
        t.rx = Some(rx);
        t.pending = Some(key.clone());
        let (s, center, stop, ctx, w, h) = (t.s.clone(), t.center, t.cancel.clone(), a.ctx.clone(), b.width, b.height);
        std::thread::spawn(move || {
            let f = if center { taglio_raster::trace_centerline } else { taglio_raster::trace };
            let r = f(&g, &s, w, h, &mut |_| !stop.load(Ordering::Relaxed));
            let _ = tx.send((key, r.map(Arc::new).map_err(|e| e.to_string())));
            ctx.request_repaint();
        });
    }
    let done = matches!(&t.result, Some((k, Ok(p))) if t.pending.is_none() && !p.is_empty() && !k.is_empty());
    match buttons(ui, &[cancel(), (tr("trace-do", "Trace"), done)]) {
        Some(1) => {
            if let Some((_, Ok(p))) = &t.result
                && let Some(m) = a.editor.project().find(id).map(|s| s.transform)
            {
                let path = (**p).clone();
                if t.delete {
                    a.edit("Trace", |p, _| {
                        p.shapes.retain(|s| s.id != id);
                        Ok(())
                    });
                }
                let mut s = Shape::path(path, None);
                s.transform = m;
                s.name = tr("traced", "Traced image").into_owned();
                a.add_shape(s);
            }
            false
        }
        Some(_) => {
            t.cancel.store(true, Ordering::Relaxed);
            false
        }
        None => true,
    }
}
// ----- parametric shapes
#[derive(Default)]
pub struct Maker {
    kind: usize,
    v: Vec<f64>,
}
type MakerKind = (&'static str, &'static str, &'static [(&'static str, &'static str, f64, f64, f64, bool)]);
const MAKERS: [MakerKind; 9] = [
    (
        "make-ring",
        "Ring",
        &[("d-outer", "Outer diameter", 40.0, 0.1, 5000.0, true), ("d-inner", "Inner diameter", 25.0, 0.05, 5000.0, true)],
    ),
    (
        "make-star",
        "Star",
        &[
            ("tips", "Points", 5.0, 3.0, 200.0, false),
            ("r-outer", "Outer radius", 20.0, 0.1, 5000.0, true),
            ("r-inner", "Inner radius", 9.0, 0.05, 5000.0, true),
        ],
    ),
    (
        "make-gear",
        "Gear",
        &[
            ("module", "Module", 2.0, 0.1, 50.0, true),
            ("teeth", "Teeth", 20.0, 6.0, 400.0, false),
            ("pressure", "Pressure angle", 20.0, 10.0, 35.0, false),
            ("bore", "Bore diameter", 5.0, 0.0, 1000.0, true),
            ("backlash", "Backlash", 0.1, 0.0, 5.0, true),
        ],
    ),
    ("make-heart", "Heart", &[("width", "Width", 40.0, 0.1, 5000.0, true), ("height", "Height", 36.0, 0.1, 5000.0, true)]),
    ("make-slot", "Slot", &[("length", "Length", 30.0, 0.1, 5000.0, true), ("width", "Width", 6.0, 0.1, 5000.0, true)]),
    (
        "make-cross",
        "Cross",
        &[
            ("size", "Size", 30.0, 0.1, 5000.0, true),
            ("arm", "Arm width", 10.0, 0.1, 5000.0, true),
            ("radius", "Corner radius", 0.0, 0.0, 1000.0, true),
        ],
    ),
    (
        "make-tag",
        "Tag with hole",
        &[
            ("width", "Width", 50.0, 0.1, 5000.0, true),
            ("height", "Height", 25.0, 0.1, 5000.0, true),
            ("radius", "Corner radius", 4.0, 0.0, 1000.0, true),
            ("hole", "Hole diameter", 4.0, 0.1, 1000.0, true),
            ("hole-edge", "Hole to edge", 5.0, 0.0, 1000.0, true),
        ],
    ),
    (
        "make-hinge",
        "Living hinge",
        &[
            ("width", "Width", 60.0, 1.0, 5000.0, true),
            ("height", "Height", 40.0, 1.0, 5000.0, true),
            ("cut-length", "Cut length", 15.0, 0.1, 1000.0, true),
            ("bridge", "Bridge", 3.0, 0.05, 1000.0, true),
            ("line-gap", "Line distance", 1.5, 0.05, 1000.0, true),
        ],
    ),
    (
        "make-box",
        "Finger-joint box",
        &[
            ("width", "Width", 80.0, 5.0, 5000.0, true),
            ("depth", "Depth", 60.0, 5.0, 5000.0, true),
            ("height", "Height", 40.0, 5.0, 5000.0, true),
            ("thickness", "Material thickness", 3.0, 0.1, 100.0, true),
            ("finger", "Finger width", 10.0, 0.5, 1000.0, true),
            ("kerf", "Kerf", 0.15, 0.0, 2.0, true),
            ("clearance", "Clearance", 0.0, 0.0, 2.0, true),
            ("lid", "Lid (0 or 1)", 1.0, 0.0, 1.0, false),
        ],
    ),
];
fn make_shapes(kind: usize, v: &[f64]) -> taglio_production::Result<Vec<(String, PathData)>> {
    let one = |p: PathData| vec![(String::new(), p)];
    Ok(match kind {
        0 => one(ps::ring(v[0], v[1])?),
        1 => one(ps::star(v[0] as u32, v[1], v[2])?),
        2 => one(ps::gear(&ps::Gear { module: v[0], teeth: v[1] as u32, pressure_angle_deg: v[2], bore_diameter: v[3], backlash: v[4] })?),
        3 => one(ps::heart(v[0], v[1])?),
        4 => one(ps::slot(v[0], v[1])?),
        5 => one(ps::cross(v[0], v[1], v[2])?),
        6 => one(ps::tag(v[0], v[1], v[2], v[3], v[4])?),
        7 => one(ps::living_hinge(Rect::new(0.0, 0.0, v[0], v[1]), v[2], v[3], v[4])?),
        _ => {
            let b = ps::box_panels(&ps::BoxSpec {
                width: v[0],
                depth: v[1],
                height: v[2],
                thickness: v[3],
                finger: v[4],
                kerf: v[5],
                clearance: v[6],
                lid: v[7] >= 0.5,
            })?;
            let at = ps::lay_out(&b, 4.0, 380.0);
            b.into_iter().zip(at).map(|(p, d)| (p.name, p.path.transformed(Affine::translate(d)))).collect()
        }
    })
}
fn draw_paths<'a>(ui: &mut Ui, h: f32, paths: impl Iterator<Item = &'a PathData> + Clone) {
    let (r, p) = ui.allocate_painter(egui::vec2(ui.available_width(), h), egui::Sense::hover());
    p.rect_filled(r.rect, 4.0, theme::canvas(ui.visuals().dark_mode).page);
    let Some(b) = taglio_document::geometry::union_bounds(paths.clone().map(|p| p.bounds())) else { return };
    let k = ((r.rect.width() - 16.0) as f64 / b.width().max(1e-6)).min((r.rect.height() - 16.0) as f64 / b.height().max(1e-6));
    let o = r.rect.center();
    let st = egui::Stroke::new(1.2, ui.visuals().strong_text_color());
    for l in paths.flat_map(|p| p.flatten(0.3 / k)) {
        let pts: Vec<_> =
            l.pts.iter().map(|q| o + egui::vec2(((q.x - b.center().x) * k) as f32, (-(q.y - b.center().y) * k) as f32)).collect();
        p.add(if l.closed { egui::Shape::closed_line(pts, st) } else { egui::Shape::line(pts, st) });
    }
}
fn maker(m: &mut Maker, a: &mut App, ui: &mut Ui) -> bool {
    heading(ui, tr("shape-maker-title", "Shape maker"));
    let before = m.kind;
    egui::ComboBox::from_id_salt("maker").selected_text(tr(MAKERS[m.kind].0, MAKERS[m.kind].1)).show_ui(ui, |ui| {
        for (i, k) in MAKERS.iter().enumerate() {
            ui.selectable_value(&mut m.kind, i, tr(k.0, k.1));
        }
    });
    if m.v.is_empty() || m.kind != before {
        m.v = MAKERS[m.kind].2.iter().map(|f| f.2).collect();
    }
    let u = a.editor.project().units;
    egui::Grid::new("maker-grid").num_columns(2).show(ui, |ui| {
        for (f, v) in MAKERS[m.kind].2.iter().zip(&mut m.v) {
            ui.label(tr(f.0, f.1));
            let n = Num::new(v).range(f.3, f.4);
            if f.5 {
                n.length(u).show(ui)
            } else {
                n.decimals(1).show(ui)
            };
            ui.end_row();
        }
    });
    let r = make_shapes(m.kind, &m.v);
    match &r {
        Ok(v) => draw_paths(ui, 200.0, v.iter().map(|p| &p.1)),
        Err(e) => {
            ui.colored_label(theme::DANGER, crate::messages::localize(&e.to_string()));
        }
    }
    match buttons(ui, &[cancel(), (tr("insert", "Insert"), r.is_ok())]) {
        Some(1) => {
            if let Ok(v) = r {
                let c = a.editor.project().workspace_rect().center();
                let b = taglio_document::geometry::union_bounds(v.iter().map(|p| p.1.bounds())).map_or(Point::ZERO, |b| b.center());
                let d = c - b;
                let mut s = if v.len() == 1 {
                    v.into_iter().map(|p| Shape::path(p.1, None)).next()
                } else {
                    let children = v
                        .into_iter()
                        .map(|(n, p)| {
                            let mut s = Shape::path(p, None);
                            s.name = n;
                            Arc::new(s)
                        })
                        .collect();
                    Some(Shape::new(ShapeKind::Group { children }, None))
                };
                if let Some(s) = s.take() {
                    a.add_shape(s.at(d.x, d.y));
                }
            }
            false
        }
        Some(_) => false,
        None => true,
    }
}
// ----- test patterns
#[derive(Default)]
pub struct Generator {
    kind: usize,
    v: Vec<f64>,
    base: ProcessSettings,
}
type Gen = (&'static str, &'static str, &'static [(&'static str, &'static str, f64)]);
const GENS: [Gen; 6] = [
    (
        "gen-material",
        "Material test (speed and power)",
        &[
            ("from-speed", "Speed from (mm/s)", 10.0),
            ("to-speed", "Speed to (mm/s)", 100.0),
            ("steps", "Steps", 6.0),
            ("from-power", "Power from (%)", 10.0),
            ("to-power", "Power to (%)", 80.0),
            ("steps", "Steps", 6.0),
        ],
    ),
    ("gen-interval", "Line interval test", &[("from", "From (mm)", 0.05), ("to", "To (mm)", 0.2), ("steps", "Steps", 6.0)]),
    ("gen-focus", "Focus test", &[("from", "From (mm)", -3.0), ("to", "To (mm)", 3.0), ("steps", "Steps", 7.0)]),
    (
        "gen-kerf",
        "Kerf comb",
        &[("thickness-mm", "Material thickness (mm)", 3.0), ("from", "From (mm)", 0.0), ("to", "To (mm)", 0.3), ("steps", "Steps", 7.0)],
    ),
    (
        "gen-pulse",
        "Galvo material test (frequency and pulse)",
        &[
            ("from-khz", "Frequency from (kHz)", 20.0),
            ("to-khz", "Frequency to (kHz)", 80.0),
            ("steps", "Steps", 5.0),
            ("from-ns", "Pulse from (ns)", 20.0),
            ("to-ns", "Pulse to (ns)", 200.0),
            ("steps", "Steps", 5.0),
        ],
    ),
    ("gen-field", "Lens field test", &[("field", "Field size (mm)", 100.0), ("points", "Points per side", 3.0)]),
];
fn generate(g: &Generator) -> taglio_production::Result<Project> {
    let v = &g.v;
    let r = |i: usize| taglio_production::Range::new(v[i], v[i + 1], v[i + 2].round().max(0.0) as u32);
    let base = g.base.clone();
    match g.kind {
        0 => pg::MaterialGrid { speed: r(0), power: r(3), base, ..Default::default() }.generate(),
        1 => pg::IntervalTest { interval: r(0), base, ..Default::default() }.generate(),
        2 => pg::FocusTest { z: r(0), base, ..Default::default() }.generate(),
        3 => pg::KerfComb { thickness: v[0], kerf: r(1), cut: base, ..Default::default() }.generate(),
        4 => pg::PulseGrid { frequency: r(0), q_pulse: r(3), base, ..Default::default() }.generate(),
        _ => pg::FieldTest { field: v[0], points: v[1].round().max(0.0) as u32, base, ..Default::default() }.generate(),
    }
}
fn generator(g: &mut Generator, a: &mut App, ui: &mut Ui) -> bool {
    heading(ui, tr("generators-title", "Test pattern"));
    let before = g.kind;
    egui::ComboBox::from_id_salt("gen").width(300.0).selected_text(tr(GENS[g.kind].0, GENS[g.kind].1)).show_ui(ui, |ui| {
        for (i, k) in GENS.iter().enumerate() {
            ui.selectable_value(&mut g.kind, i, tr(k.0, k.1));
        }
    });
    if g.v.is_empty() || g.kind != before {
        g.v = GENS[g.kind].2.iter().map(|f| f.2).collect();
        g.base = ProcessSettings::with_mode(if matches!(g.kind, 0 | 1 | 4) { ProcessMode::Fill } else { ProcessMode::Line });
    }
    let r = generate(g);
    ui.columns(2, |c| {
        egui::Grid::new("gen-grid").num_columns(2).show(&mut c[0], |ui| {
            for (i, (f, v)) in GENS[g.kind].2.iter().zip(&mut g.v).enumerate() {
                ui.label(tr(f.0, f.1));
                ui.push_id(i, |ui| Num::new(v).named(f.1).show(ui));
                ui.end_row();
            }
            ui.label(tr("speed", "Speed"));
            Num::new(&mut g.base.speed.0).range(0.01, 50000.0).suffix("mm/s").show(ui);
            ui.end_row();
            ui.label(tr("power", "Power"));
            Num::new(&mut g.base.max_power.0).range(0.0, 100.0).suffix("%").show(ui);
            ui.end_row();
            ui.label(tr("line-interval", "Line interval"));
            Num::new(&mut g.base.fill.interval.0).range(0.005, 10.0).suffix("mm").show(ui);
            ui.end_row();
        });
        let ui = &mut c[1];
        match &r {
            Ok(p) => {
                let now = a.now();
                let res = taglio_document::resolve::Resolver::new(&*a.text, p, &now);
                let paths: Vec<PathData> = p.shapes.iter().filter_map(|s| arrange::world_path(&res, s).ok()).collect();
                draw_paths(ui, 260.0, paths.iter());
                ui.label(&p.notes);
            }
            Err(e) => {
                ui.colored_label(theme::DANGER, crate::messages::localize(&e.to_string()));
            }
        }
    });
    ui.weak(tr("gen-hint", "The pattern becomes normal artwork with its own operations. Preview it, then start it like any job."));
    match buttons(ui, &[cancel(), (tr("gen-new", "New project"), r.is_ok()), (tr("gen-insert", "Insert into project"), r.is_ok())]) {
        Some(i @ 1..) => {
            if let Ok(mut q) = r {
                if i == 1 {
                    if a.editor.is_dirty() {
                        a.toast(Level::Warn, tr("gen-dirty", "Save or discard your changes first."));
                        return true;
                    }
                    let d = a.device();
                    (q.workspace, q.device) = ((d.width, d.height), Some(d.id));
                    a.replace(q, None);
                    a.editor.mark_unsaved();
                } else {
                    let off = (5.0, 5.0);
                    a.edit("Insert test pattern", |p, sel| {
                        *sel = taglio_library::art::insert_fragment(&q, p, off, taglio_library::art::OperationPolicy::AddNew)
                            .into_iter()
                            .collect();
                        taglio_library::checklist::append_note(&mut p.notes, &q.notes, clock());
                        Ok(())
                    });
                }
            }
            false
        }
        Some(_) => false,
        None => true,
    }
}
