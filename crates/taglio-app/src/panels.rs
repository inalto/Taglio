//! Window layout: menu, toolbars, dockable panels, colour bar and status bar.
use crate::app::{App, Level};
use crate::field::Num;
use crate::i18n::tr;
use crate::tools::Tool;
use crate::{commands, icons, theme};
use eframe::egui::{self, RichText, Ui, vec2};
use egui_dock::{DockArea, DockState, NodeIndex, TabViewer};
use serde::{Deserialize, Serialize};
use std::borrow::Cow;
use std::collections::BTreeSet;
use taglio_document::editor::OrphanPolicy;
use taglio_document::geometry::units;
use taglio_document::geometry::{Affine, Point};
use taglio_document::*;
use taglio_library::materials::{LinkState, MaterialInfo};

type Text = Cow<'static, str>;
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum Tab {
    Canvas,
    Preview,
    Operations,
    Properties,
    Materials,
    Art,
    Laser,
    Jog,
    Console,
    Files,
    MachineSettings,
    Variables,
    Camera,
    Optimization,
    Rotary,
    PrintCut,
    Repeat,
}
impl Tab {
    pub const ALL: [Tab; 17] = [
        Tab::Canvas,
        Tab::Preview,
        Tab::Operations,
        Tab::Properties,
        Tab::Materials,
        Tab::Art,
        Tab::Laser,
        Tab::Jog,
        Tab::Console,
        Tab::Files,
        Tab::MachineSettings,
        Tab::Variables,
        Tab::Camera,
        Tab::Optimization,
        Tab::Rotary,
        Tab::PrintCut,
        Tab::Repeat,
    ];
    pub fn title(self) -> Text {
        match self {
            Tab::Canvas => tr("tab-canvas", "Design"),
            Tab::Preview => tr("tab-preview", "Preview"),
            Tab::Operations => tr("tab-operations", "Operations"),
            Tab::Properties => tr("tab-properties", "Shape"),
            Tab::Materials => tr("tab-materials", "Materials"),
            Tab::Art => tr("tab-art", "Art library"),
            Tab::Laser => tr("tab-laser", "Laser"),
            Tab::Jog => tr("tab-jog", "Move"),
            Tab::Console => tr("tab-console", "Console"),
            Tab::Files => tr("tab-files", "Controller files"),
            Tab::MachineSettings => tr("tab-machine", "Machine settings"),
            Tab::Variables => tr("tab-variables", "Variable text"),
            Tab::Camera => tr("tab-camera", "Camera"),
            Tab::Optimization => tr("tab-optimization", "Cut order"),
            Tab::Rotary => tr("tab-rotary", "Rotary"),
            Tab::PrintCut => tr("tab-print-cut", "Print and cut"),
            Tab::Repeat => tr("tab-repeat", "Repeat"),
        }
    }
}
#[derive(Default)]
pub struct PanelState {
    pub title: String,
    /// Millimetres per unit for files without units; zero counts as one.
    pub import_unit: f64,
    pub text_focus: bool,
    layer: usize,
    hidden: Option<DockState<Tab>>,
    material_query: String,
    material_name: String,
    material_thickness: f64,
    material: Option<taglio_library::materials::MaterialId>,
    preset_name: String,
    art_query: String,
    art_name: String,
    art_tags: String,
    preset_image: String,
    csv_header: bool,
    pub settings: crate::settings::Draft,
}
impl PanelState {
    /// The hotkey editor waits for a key.
    pub fn capturing(&self) -> bool {
        self.settings.capture.is_some()
    }
}
/// Panels that were never drawn have no place yet, which JSON stores as null.
pub fn stored_layout(mut v: serde_json::Value) -> Option<DockState<Tab>> {
    fn mend(v: &mut serde_json::Value) {
        match v {
            serde_json::Value::Array(a) => a.iter_mut().for_each(mend),
            serde_json::Value::Object(o) => {
                o.iter_mut().for_each(|(k, v)| if v.is_null() && matches!(k.as_str(), "x" | "y") { *v = 0.0.into() } else { mend(v) })
            }
            _ => {}
        }
    }
    mend(&mut v);
    serde_json::from_value(v).ok()
}
pub fn default_layout(beginner: bool) -> DockState<Tab> {
    let mut d = DockState::new(vec![Tab::Canvas, Tab::Preview]);
    let s = d.main_surface_mut();
    let right = if beginner {
        vec![Tab::Operations, Tab::Properties]
    } else {
        vec![Tab::Operations, Tab::Properties, Tab::Materials, Tab::Art, Tab::Optimization]
    };
    let [_, r] =
        if crate::i18n::rtl() { s.split_left(NodeIndex::root(), 0.26, right) } else { s.split_right(NodeIndex::root(), 0.74, right) };
    let low = if beginner { vec![Tab::Laser, Tab::Jog] } else { vec![Tab::Laser, Tab::Jog, Tab::Console, Tab::Camera] };
    s.split_below(r, 0.52, low);
    d
}
fn is_open(a: &App, t: Tab) -> bool {
    a.dock.find_tab(&t).is_some()
}
pub fn focus(a: &mut App, t: Tab) {
    if !is_open(a, t) {
        if t == Tab::Preview || t == Tab::Canvas {
            a.dock.main_surface_mut().push_to_first_leaf(t);
        } else {
            a.dock.push_to_focused_leaf(t);
        }
    }
    if let Some(at) = a.dock.find_tab(&t) {
        let _ = a.dock.set_active_tab(at);
    }
}
pub fn focus_named(a: &mut App, name: &str) {
    if let Some(t) = Tab::ALL.iter().find(|t| format!("{t:?}").eq_ignore_ascii_case(name)) {
        focus(a, *t);
        if *t == Tab::Preview {
            crate::preview::open(a);
        }
    }
}
pub fn toggle_side(a: &mut App) {
    match a.panel.hidden.take() {
        Some(d) => a.dock = d,
        None => a.panel.hidden = Some(std::mem::replace(&mut a.dock, DockState::new(vec![Tab::Canvas, Tab::Preview]))),
    }
}
pub fn window_menu(a: &mut App, ui: &mut Ui) {
    for t in Tab::ALL {
        let mut on = is_open(a, t);
        if ui.checkbox(&mut on, t.title()).clicked() {
            if on {
                focus(a, t);
            } else if t != Tab::Canvas
                && let Some(at) = a.dock.find_tab(&t)
            {
                a.dock.remove_tab(at);
            }
        }
    }
    ui.separator();
    let names: Vec<String> = a.prefs.layouts.keys().filter(|k| *k != "last").cloned().collect();
    for n in names {
        ui.horizontal(|ui| {
            if ui.button(&n).clicked()
                && let Some(d) = a.prefs.layouts.get(&n).and_then(|v| stored_layout(v.clone()))
            {
                a.dock = d;
                ui.close();
            }
            if ui.small_button("×").clicked() {
                a.prefs.layouts.remove(&n);
            }
        });
    }
    if ui.button(tr("layout-save", "Store this layout")).clicked()
        && let Ok(v) = serde_json::to_value(&a.dock)
    {
        let n = (1..).map(|i| format!("{} {i}", tr("layout", "Layout"))).find(|n| !a.prefs.layouts.contains_key(n)).unwrap_or_default();
        a.prefs.layouts.insert(n, v);
    }
}
struct Viewer<'a>(&'a mut App);
impl TabViewer for Viewer<'_> {
    type Tab = Tab;
    fn id(&mut self, t: &mut Tab) -> egui::Id {
        egui::Id::unique(*t)
    }
    fn title(&mut self, t: &mut Tab) -> egui::WidgetText {
        t.title().into_owned().into()
    }
    fn is_closeable(&self, t: &Tab) -> bool {
        *t != Tab::Canvas
    }
    fn scroll_bars(&self, t: &Tab) -> [bool; 2] {
        [false, !matches!(t, Tab::Canvas | Tab::Preview | Tab::Console | Tab::Camera)]
    }
    fn ui(&mut self, ui: &mut Ui, t: &mut Tab) {
        let a = &mut *self.0;
        match t {
            Tab::Canvas => crate::canvas::show(a, ui),
            Tab::Preview => crate::preview::panel(a, ui),
            Tab::Operations => operations(a, ui),
            Tab::Properties => properties(a, ui),
            Tab::Materials => materials(a, ui),
            Tab::Art => art(a, ui),
            Tab::Laser => crate::machine::laser_panel(a, ui),
            Tab::Jog => crate::machine::jog_panel(a, ui),
            Tab::Console => crate::machine::console_panel(a, ui),
            Tab::Files => crate::machine::files_panel(a, ui),
            Tab::MachineSettings => crate::machine::settings_panel(a, ui),
            Tab::Variables => variables(a, ui),
            Tab::Camera => crate::camera::panel(a, ui),
            Tab::Optimization => optimization(a, ui),
            Tab::Rotary => rotary(a, ui),
            Tab::PrintCut => print_cut(a, ui),
            Tab::Repeat => crate::production::panel(a, ui),
        }
    }
}
pub fn window(a: &mut App, ui: &mut Ui) {
    egui::Panel::top("menu").show(ui, |ui| commands::menu_bar(a, ui));
    egui::Panel::top("bar").show(ui, |ui| toolbar(a, ui));
    egui::Panel::bottom("status").show(ui, |ui| status(a, ui));
    egui::Panel::bottom("colours").show(ui, |ui| palette(a, ui));
    let side = if crate::i18n::rtl() { egui::Panel::right("tools") } else { egui::Panel::left("tools") };
    side.resizable(false).exact_size(40.0).show(ui, |ui| tools(a, ui));
    egui::CentralPanel::no_frame().show(ui, |ui| {
        let mut dock = std::mem::replace(&mut a.dock, DockState::new(vec![]));
        let style = egui_dock::Style::from_egui(ui.style());
        DockArea::new(&mut dock).style(style).show_inside(ui, &mut Viewer(a));
        // A command may have replaced the layout meanwhile.
        if a.dock.iter_all_tabs().next().is_none() {
            a.dock = dock;
        } else if a.dock.iter_all_tabs().count() == 1 {
            let t = a.dock.iter_all_tabs().next().map_or(Tab::Canvas, |t| *t.1);
            a.dock = dock;
            focus(a, t);
        }
    });
    toasts(a);
}
fn tools(a: &mut App, ui: &mut Ui) {
    egui::ScrollArea::vertical().scroll_bar_visibility(egui::scroll_area::ScrollBarVisibility::AlwaysHidden).show(ui, |ui| {
        ui.spacing_mut().item_spacing.y = 2.0;
        for (t, icon, id, en) in Tool::BAR {
            if icons::button(ui, icon, &tr(id, en), a.tool == t, true).clicked() {
                a.tool = t;
                a.tools.reset();
            }
        }
    });
}
fn toolbar(a: &mut App, ui: &mut Ui) {
    let size = vec2(ui.available_width(), ui.spacing().interact_size.y);
    ui.allocate_ui_with_layout(size, crate::i18n::row().with_main_wrap(true), |ui| {
        for g in [
            &["new", "open", "save", "import"][..],
            &["undo", "redo"],
            &["zoom-page", "zoom-selection", "filled"],
            &["preview", "frame", "job-start", "job-stop"],
        ] {
            for id in g {
                commands::tool_button(a, ui, id);
            }
            ui.separator();
        }
        transform(a, ui);
    });
}
/// Position, size and rotation of the selection.
fn transform(a: &mut App, ui: &mut Ui) {
    let u = a.editor.project().units;
    let ids: Vec<ShapeId> = a.editor.selection().iter().copied().collect();
    let Some(b) = a.scene.bounds(ids.iter().copied()) else {
        return;
    };
    let anchor = Anchor::CENTER;
    let c = anchor.of(b);
    let (mut x, mut y, mut w, mut h, mut turn) = (c.x, c.y, b.width(), b.height(), 0.0);
    let f = |ui: &mut Ui, l: &str, v: &mut f64, min: f64| {
        ui.label(l);
        Num::new(v).range(min, 1e5).length(u).width(74.0).named(l).show(ui).changed()
    };
    let moved = f(ui, "X", &mut x, -1e5) | f(ui, "Y", &mut y, -1e5);
    let wide = f(ui, "W", &mut w, 0.001);
    let high = f(ui, "H", &mut h, 0.001);
    ui.toggle_value(&mut a.keep_aspect, "🔒").on_hover_text(tr("keep-aspect", "Keep proportions"));
    ui.label("∠");
    let turned = Num::new(&mut turn)
        .range(-360.0, 360.0)
        .suffix("°")
        .width(60.0)
        .named("rotation")
        .show(ui)
        .on_hover_text(tr("rotate-by", "Rotate by this angle"))
        .changed();
    let mut m = None;
    if moved {
        m = Some(Affine::translate((x - c.x, y - c.y)));
    } else if wide || high {
        let (mut sx, mut sy) = (if b.width() > 1e-9 { w / b.width() } else { 1.0 }, if b.height() > 1e-9 { h / b.height() } else { 1.0 });
        if a.keep_aspect {
            (sx, sy) = if wide { (sx, sx) } else { (sy, sy) };
        }
        m = Some(Affine::translate(c.to_vec2()) * Affine::scale_non_uniform(sx, sy) * Affine::translate(-c.to_vec2()));
    } else if turned && turn != 0.0 {
        m = Some(Affine::rotate_about(turn.to_radians(), c));
    }
    if let Some(m) = m {
        a.apply(|e| e.transform_selection(m, "Transform", None));
    }
}
fn palette(a: &mut App, ui: &mut Ui) {
    let size = vec2(ui.available_width(), ui.spacing().interact_size.y);
    ui.allocate_ui_with_layout(size, crate::i18n::row().with_main_wrap(true), |ui| {
        ui.spacing_mut().item_spacing.x = 3.0;
        for o in a.editor.project().operations.clone() {
            let (r, resp) = ui.allocate_exact_size(vec2(26.0, 18.0), egui::Sense::click());
            resp.widget_info(|| egui::WidgetInfo::labeled(egui::accesskit::Role::Button, true, &o.name));
            ui.painter().rect(r, 3.0, theme::rgb(o.color), ui.visuals().widgets.noninteractive.fg_stroke, egui::StrokeKind::Inside);
            if a.current_op == Some(o.id) {
                ui.painter().rect_stroke(r, 3.0, egui::Stroke::new(2.0, ui.visuals().strong_text_color()), egui::StrokeKind::Outside);
            }
            if resp.on_hover_text(format!("{}\n{}", o.name, tr("palette-hint", "Click: use for new and selected shapes"))).clicked() {
                a.current_op = Some(o.id);
                if !a.editor.selection().is_empty() {
                    a.apply(|e| e.assign_operation(o.id));
                }
            }
        }
        if ui.button("+").on_hover_text(tr("op-add", "Add operation")).clicked() {
            add_operation(a, ProcessMode::Line);
        }
    });
}
fn status(a: &mut App, ui: &mut Ui) {
    let size = vec2(ui.available_width(), ui.spacing().interact_size.y);
    ui.allocate_ui_with_layout(size, crate::i18n::row(), |ui| {
        let u = a.editor.project().units;
        let t = a.cursor.map_or_else(|| "X —  Y —".into(), |c| format!("X {:.2}  Y {:.2} {}", u.from_mm(c.x), u.from_mm(c.y), u.suffix()));
        ui.add_sized([170.0, 18.0], egui::Label::new(RichText::new(t).monospace()));
        ui.separator();
        ui.label(if a.status.is_empty() { a.tool.hint().into_owned() } else { a.status.clone() });
        ui.with_layout(crate::i18n::row_end(), |ui| {
            crate::machine::status_line(a, ui);
            for j in &a.jobs {
                ui.separator();
                let (stage, f) = j.progress();
                if ui.small_button("×").on_hover_text(tr("cancel", "Cancel")).clicked() {
                    j.cancel();
                }
                ui.add(egui::ProgressBar::new(f as f32).desired_width(110.0).animate(true));
                ui.label(if j.cancelling() {
                    tr("cancelling", "Cancelling…").into_owned()
                } else if stage.is_empty() {
                    j.title.clone()
                } else {
                    format!("{} · {stage}", j.title)
                });
            }
            let n = a.editor.selection().len();
            if n > 0 {
                ui.separator();
                ui.label(format!("{n} {}", tr("selected", "selected")));
            }
        });
    });
}
fn toasts(a: &mut App) {
    let mut gone = None;
    egui::Area::new(egui::Id::unique("toasts")).anchor(egui::Align2::RIGHT_BOTTOM, vec2(-14.0, -64.0)).order(egui::Order::Foreground).show(
        &a.ctx.clone(),
        |ui| {
            for (i, t) in a.toasts.iter().enumerate() {
                let life = match t.level {
                    Level::Info => 5.0,
                    Level::Warn => 12.0,
                    Level::Error => 30.0,
                };
                if t.at.elapsed().as_secs_f32() > life {
                    gone = Some(i);
                }
                let c = match t.level {
                    Level::Info => theme::SAFE,
                    Level::Warn => theme::WARN,
                    Level::Error => theme::DANGER,
                };
                egui::Frame::popup(ui.style()).stroke(egui::Stroke::new(1.5, c)).show(ui, |ui| {
                    ui.set_width(330.0);
                    ui.horizontal_top(|ui| {
                        ui.add(egui::Label::new(&t.text).wrap());
                        if ui.small_button("×").clicked() {
                            gone = Some(i);
                        }
                    });
                });
            }
        },
    );
    if let Some(i) = gone {
        a.toasts.remove(i);
    }
}
// ----- operations
pub fn mode_name(m: ProcessMode) -> Text {
    match m {
        ProcessMode::Line => tr("mode-line", "Line"),
        ProcessMode::Fill => tr("mode-fill", "Fill"),
        ProcessMode::OffsetFill => tr("mode-offset", "Offset fill"),
        ProcessMode::Image => tr("mode-image", "Image"),
    }
}
fn add_operation(a: &mut App, m: ProcessMode) {
    let mut id = None;
    a.edit("Add operation", |p, _| {
        let o = Operation::new(p.operations.len(), m);
        id = Some(o.id);
        p.operations.push(o);
        Ok(())
    });
    a.current_op = id;
}
fn operations(a: &mut App, ui: &mut Ui) {
    let ops = a.editor.project().operations.clone();
    let su = a.editor.project().speed_units;
    let (mut swap, mut change) = (None, None);
    egui::Grid::new("ops-list").striped(true).num_columns(6).spacing([6.0, 4.0]).min_col_width(18.0).show(ui, |ui| {
        for (i, o) in ops.iter().enumerate() {
            let (r, resp) = ui.allocate_exact_size(vec2(22.0, 18.0), egui::Sense::click());
            ui.painter().rect(r, 3.0, theme::rgb(o.color), ui.visuals().widgets.noninteractive.fg_stroke, egui::StrokeKind::Inside);
            let l = &o.layers[0];
            let on = a.current_op == Some(o.id);
            if resp.clicked() | ui.selectable_label(on, RichText::new(&o.name).strong()).clicked() {
                a.current_op = Some(o.id);
                a.panel.layer = 0;
            }
            ui.label(if o.layers.len() > 1 {
                format!("{} +{}", mode_name(l.mode), o.layers.len() - 1)
            } else {
                mode_name(l.mode).into_owned()
            });
            ui.label(format!("{:.0} · {:.0} %", su.display(l.speed), l.max_power.0));
            let mut q = o.clone();
            ui.checkbox(&mut q.output, "").on_hover_text(tr("op-output", "Send to the machine"));
            ui.toggle_value(&mut q.visible, "👁").on_hover_text(tr("visible", "Visible"));
            if q != *o {
                change = Some(q);
            }
            ui.horizontal(|ui| {
                if ui.add_enabled(i > 0, egui::Button::new("⏶").small()).on_hover_text(tr("op-up", "Earlier")).clicked() {
                    swap = Some((i, i - 1));
                }
                if ui.add_enabled(i + 1 < ops.len(), egui::Button::new("⏷").small()).on_hover_text(tr("op-down", "Later")).clicked() {
                    swap = Some((i, i + 1));
                }
            });
            ui.end_row();
        }
    });
    if let Some((i, j)) = swap {
        a.edit("Reorder operations", |p, _| {
            p.operations.swap(i, j);
            Ok(())
        });
    }
    if let Some(q) = change {
        a.edit("Operation", |p, _| {
            let o = p.operation_mut(q.id)?;
            *o = q;
            Ok(())
        });
    }
    ui.horizontal_wrapped(|ui| {
        ui.menu_button(tr("op-add", "Add operation"), |ui| {
            for m in [ProcessMode::Line, ProcessMode::Fill, ProcessMode::OffsetFill, ProcessMode::Image] {
                if ui.button(mode_name(m)).clicked() {
                    add_operation(a, m);
                    ui.close();
                }
            }
        });
        if let Some(id) = a.current_op.filter(|_| ops.len() > 1)
            && ui.button(tr("delete", "Delete")).clicked()
        {
            if a.editor.shapes_using(id) > 0 {
                a.dialog = Some(crate::dialogs::Dialog::DeleteOperation(id));
            } else {
                a.apply(|e| e.delete_operation(id, OrphanPolicy::Unassign));
            }
        }
    });
    let Some(o) = a.current_op.and_then(|id| a.editor.project().operation(id)).cloned() else { return };
    ui.separator();
    let mut q = o.clone();
    ui.horizontal(|ui| {
        ui.color_edit_button_srgb(&mut q.color);
        ui.add(egui::TextEdit::singleline(&mut q.name).desired_width(140.0));
        ui.label(tr("priority", "Priority"));
        ui.add(egui::DragValue::new(&mut q.priority));
    });
    link(a, &mut q, ui);
    a.panel.layer = a.panel.layer.min(q.layers.len() - 1);
    if !a.prefs.general.beginner_mode || q.layers.len() > 1 {
        ui.horizontal_wrapped(|ui| {
            for i in 0..q.layers.len() {
                ui.selectable_value(&mut a.panel.layer, i, format!("{} {}", tr("layer", "Step"), i + 1));
            }
            if ui.small_button("+").on_hover_text(tr("layer-add", "Add a processing step to the same shapes")).clicked() {
                q.layers.push(q.layers[a.panel.layer].clone());
                a.panel.layer = q.layers.len() - 1;
            }
            if ui
                .add_enabled(q.layers.len() > 1, egui::Button::new("−").small())
                .on_hover_text(tr("layer-remove", "Remove this step"))
                .clicked()
            {
                q.layers.remove(a.panel.layer);
                a.panel.layer = a.panel.layer.min(q.layers.len() - 1);
            }
        });
    }
    let i = a.panel.layer;
    process(a, &mut q.layers[i], ui);
    if q != o {
        a.edit_key("Operation settings", &format!("op{}", o.id.0), |p, _| {
            let o = p.operation_mut(q.id)?;
            *o = q;
            Ok(())
        });
    }
}
fn link(a: &mut App, o: &mut Operation, ui: &mut Ui) {
    let state = a.materials.link_state(o);
    if state == LinkState::Unlinked {
        return;
    }
    let name =
        o.preset.as_ref().and_then(|p| a.materials.preset(p.id)).map(|(m, p)| format!("{} · {}", m.info.name, p.name)).unwrap_or_default();
    ui.horizontal_wrapped(|ui| {
        ui.label(format!("🔗 {name}"));
        match state {
            LinkState::InSync => {}
            LinkState::PresetMissing => {
                ui.colored_label(theme::WARN, tr("link-missing", "not in the library"));
            }
            LinkState::LibraryChanged => {
                ui.colored_label(theme::WARN, tr("link-library", "library is newer"));
            }
            _ => {
                ui.colored_label(theme::WARN, tr("link-changed", "changed here"));
            }
        }
        if !matches!(state, LinkState::InSync | LinkState::PresetMissing) {
            if ui.small_button(tr("link-take", "Take from library")).clicked() {
                let r = a.materials.update_from_library(o);
                a.report(r);
            }
            if ui.small_button(tr("link-store", "Store in library")).clicked() {
                let r = a.materials.update_library_from_operation(o);
                a.report(r);
                a.save_materials();
            }
        }
        if ui.small_button(tr("link-break", "Unlink")).clicked() {
            o.preset = None;
        }
    });
}
/// All settings of one processing step.
fn process(a: &App, l: &mut ProcessSettings, ui: &mut Ui) {
    use taglio_document::device::Capability as C;
    let (su, dev, simple) = (a.editor.project().speed_units, a.device(), a.prefs.general.beginner_mode);
    let g = |id: &'static str| egui::Grid::new(id).num_columns(2).spacing([10.0, 5.0]);
    fn num<'v>(ui: &mut Ui, key: &str, en: &'static str, n: impl FnOnce(&str) -> Num<'v>) {
        let l = tr(key, en);
        ui.label(l.clone());
        n(&l).show(ui);
        ui.end_row();
    }
    fn flag(ui: &mut Ui, key: &str, en: &'static str, v: &mut bool) {
        let r = ui.label(tr(key, en));
        ui.checkbox(v, "").labelled_by(r.id);
        ui.end_row();
    }
    g("process").show(ui, |ui| {
        ui.label(tr("mode", "Mode"));
        egui::ComboBox::from_id_salt("mode").selected_text(mode_name(l.mode)).show_ui(ui, |ui| {
            for m in [ProcessMode::Line, ProcessMode::Fill, ProcessMode::OffsetFill, ProcessMode::Image] {
                ui.selectable_value(&mut l.mode, m, mode_name(m));
            }
        });
        ui.end_row();
        num(ui, "speed", "Speed", |_| Num::new(&mut l.speed.0).range(0.01, 50_000.0).speed(su));
        num(ui, "max-power", "Power", |_| Num::new(&mut l.max_power.0).range(0.0, 100.0).suffix("%"));
        if !simple || l.min_power != l.max_power {
            num(ui, "min-power", "Lowest power", |_| Num::new(&mut l.min_power.0).range(0.0, 100.0).suffix("%"));
        }
        ui.label(tr("passes-title", "Passes"));
        ui.add(egui::DragValue::new(&mut l.passes).range(1..=1000));
        ui.end_row();
        flag(ui, "enabled", "Enabled", &mut l.enabled);
        if dev.can(C::AirAssist) {
            flag(ui, "air", "Air assist", &mut l.air_assist);
        }
        if l.mode != ProcessMode::Line {
            num(ui, "line-interval", "Line interval", |_| Num::new(&mut l.fill.interval.0).range(0.005, 50.0).decimals(3).suffix("mm"));
        }
    });
    ui.weak(match l.mode {
        ProcessMode::Line => String::new(),
        _ => format!(
            "{:.0} {} · {:.0} dpi",
            1.0 / l.fill.interval.0.max(1e-6),
            tr("lines-mm", "lines per mm"),
            25.4 / l.fill.interval.0.max(1e-6)
        ),
    });
    for p in l.problems() {
        ui.colored_label(theme::DANGER, crate::messages::localize(&p));
    }
    if simple {
        return;
    }
    if matches!(l.mode, ProcessMode::Fill | ProcessMode::Image) {
        egui::CollapsingHeader::new(tr("fill-settings", "Fill")).show(ui, |ui| {
            g("fill").show(ui, |ui| {
                num(ui, "angle", "Angle", |_| Num::new(&mut l.fill.angle.0).range(-360.0, 360.0).suffix("°"));
                num(ui, "angle-step", "Angle change per pass", |_| {
                    Num::new(&mut l.fill.angle_increment.0).range(-360.0, 360.0).suffix("°")
                });
                num(ui, "overscan", "Overscan", |_| Num::new(&mut l.fill.overscan.0).range(0.0, 200.0).suffix("mm"));
                flag(ui, "bidirectional", "Both directions", &mut l.fill.bidirectional);
                if l.mode == ProcessMode::Fill {
                    flag(ui, "cross-hatch", "Cross-hatch", &mut l.fill.cross_hatch);
                    flag(ui, "flood", "Skip empty areas", &mut l.fill.flood);
                    flag(ui, "auto-rotate", "Turn lines with the shape", &mut l.fill.auto_rotate);
                    flag(ui, "group-all", "Fill all shapes together", &mut l.fill.group_all);
                }
            })
        });
    }
    if l.mode == ProcessMode::OffsetFill {
        g("rings").show(ui, |ui| {
            let mut on = l.max_rings.is_some();
            flag(ui, "limit-rings", "Limit rings", &mut on);
            if on != l.max_rings.is_some() {
                l.max_rings = on.then_some(5);
            }
            if let Some(r) = &mut l.max_rings {
                ui.label(tr("rings", "Rings"));
                ui.add(egui::DragValue::new(r).range(1..=10_000));
                ui.end_row();
            }
        });
    }
    if l.mode == ProcessMode::Line {
        egui::CollapsingHeader::new(tr("cut-settings", "Cutting")).show(ui, |ui| {
            g("cut").show(ui, |ui| {
                num(ui, "kerf-offset", "Kerf offset", |_| Num::new(&mut l.kerf.0).range(-5.0, 5.0).decimals(3).suffix("mm"));
                num(ui, "overcut", "Overcut", |_| Num::new(&mut l.overcut.0).range(0.0, 100.0).suffix("mm"));
                num(ui, "pierce", "Pierce time", |_| Num::new(&mut l.pierce.0).range(0.0, 60_000.0).suffix("ms"));
                ui.label(tr("direction", "Direction"));
                let name = |d: Direction| match d {
                    Direction::AsDrawn => tr("dir-drawn", "As drawn"),
                    Direction::Conventional => tr("dir-conventional", "Conventional"),
                    Direction::Climb => tr("dir-climb", "Climb"),
                };
                egui::ComboBox::from_id_salt("dir").selected_text(name(l.direction)).show_ui(ui, |ui| {
                    for d in [Direction::AsDrawn, Direction::Conventional, Direction::Climb] {
                        ui.selectable_value(&mut l.direction, d, name(d));
                    }
                });
                ui.end_row();
            })
        });
        egui::CollapsingHeader::new(tr("leads", "Lead-in and lead-out")).show(ui, |ui| {
            for (key, en, s) in [("lead-in", "Lead-in", &mut l.lead_in), ("lead-out", "Lead-out", &mut l.lead_out)] {
                ui.checkbox(&mut s.enabled, tr(key, en));
                if s.enabled {
                    ui.horizontal(|ui| {
                        ui.selectable_value(&mut s.kind, LeadKind::Line, tr("lead-line", "Line"));
                        ui.selectable_value(&mut s.kind, LeadKind::Arc, tr("lead-arc", "Arc"));
                        Num::new(&mut s.length.0).range(0.01, 200.0).suffix("mm").named(en).show(ui);
                        Num::new(&mut s.angle.0).range(0.0, 180.0).suffix("°").named(key).show(ui);
                    });
                }
            }
        });
        egui::CollapsingHeader::new(tr("tabs", "Holding tabs")).show(ui, |ui| {
            let t = &mut l.tabs;
            ui.checkbox(&mut t.enabled, tr("tabs-on", "Leave tabs"));
            if t.enabled {
                g("tabs").show(ui, |ui| {
                    num(ui, "tab-width", "Width", |_| Num::new(&mut t.width.0).range(0.01, 100.0).suffix("mm"));
                    num(ui, "tab-power", "Power in tabs", |_| Num::new(&mut t.power.0).range(0.0, 100.0).suffix("%"));
                    ui.label(tr("tab-placement", "Placement"));
                    ui.horizontal(|ui| {
                        if ui
                            .selectable_label(t.placement == TabPlacement::Manual, tr("tab-manual", "By hand"))
                            .on_hover_text(tr("tab-manual-hint", "Place them with the tab tool"))
                            .clicked()
                        {
                            t.placement = TabPlacement::Manual;
                        }
                        if ui.selectable_label(matches!(t.placement, TabPlacement::Count(_)), tr("tab-count", "Number")).clicked() {
                            t.placement = TabPlacement::Count(4);
                        }
                        if ui.selectable_label(matches!(t.placement, TabPlacement::Spacing(_)), tr("tab-spacing", "Spacing")).clicked() {
                            t.placement = TabPlacement::Spacing(units::Mm(50.0));
                        }
                        match &mut t.placement {
                            TabPlacement::Count(n) => {
                                ui.add(egui::DragValue::new(n).range(1..=1000));
                            }
                            TabPlacement::Spacing(s) => {
                                Num::new(&mut s.0).range(0.5, 10_000.0).suffix("mm").named("tab spacing").show(ui);
                            }
                            TabPlacement::Manual => {}
                        }
                    });
                    ui.end_row();
                    let mut on = t.perforation.is_some();
                    flag(ui, "perforated", "Perforated", &mut on);
                    if on != t.perforation.is_some() {
                        t.perforation = on.then_some(units::Mm(0.3));
                    }
                    if let Some(p) = &mut t.perforation {
                        num(ui, "perforation", "Perforation length", |_| Num::new(&mut p.0).range(0.05, 20.0).suffix("mm"));
                    }
                });
            }
        });
    }
    if dev.can(C::ZAxis) {
        g("z").show(ui, |ui| {
            num(ui, "z-offset", "Z offset", |_| Num::new(&mut l.z_offset.0).range(-500.0, 500.0).suffix("mm"));
            num(ui, "z-step", "Z step per pass", |_| Num::new(&mut l.z_step.0).range(-100.0, 100.0).suffix("mm"));
        });
    }
    if [C::Frequency, C::QPulse, C::GalvoTiming].iter().any(|c| dev.can(*c)) {
        egui::CollapsingHeader::new(tr("source", "Laser source")).show(ui, |ui| {
            g("source").show(ui, |ui| {
                let s = &mut l.source;
                for (key, en, v, unit, d, c) in [
                    ("frequency", "Frequency", &mut s.frequency_khz, "kHz", 30.0, C::Frequency),
                    ("q-pulse", "Pulse length", &mut s.q_pulse_ns, "ns", 200.0, C::QPulse),
                    ("on-delay", "Laser on delay", &mut s.laser_on_delay_us, "µs", 100.0, C::GalvoTiming),
                    ("off-delay", "Laser off delay", &mut s.laser_off_delay_us, "µs", 100.0, C::GalvoTiming),
                    ("end-delay", "End delay", &mut s.mark_end_delay_us, "µs", 300.0, C::GalvoTiming),
                    ("polygon-delay", "Corner delay", &mut s.polygon_delay_us, "µs", 50.0, C::GalvoTiming),
                ] {
                    if !dev.can(c) {
                        continue;
                    }
                    let mut on = v.is_some();
                    ui.checkbox(&mut on, tr(key, en));
                    if on != v.is_some() {
                        *v = on.then_some(d);
                    }
                    if let Some(v) = v {
                        Num::new(v).range(-10_000.0, 100_000.0).suffix(unit).named(en).show(ui);
                    } else {
                        ui.weak(tr("device-default", "device default"));
                    }
                    ui.end_row();
                }
            })
        });
    }
}
// ----- shape
fn properties(a: &mut App, ui: &mut Ui) {
    let sel: Vec<Shape> = a.editor.selected().into_iter().cloned().collect();
    let Some(first) = sel.first().cloned() else {
        ui.weak(tr("why-select", "Select something first"));
        text_defaults(a, ui);
        return;
    };
    let mut s = first.clone();
    if sel.len() > 1 {
        ui.strong(format!("{} {}", sel.len(), tr("selected", "selected")));
    } else {
        ui.horizontal(|ui| {
            ui.strong(first.kind_name());
            ui.add(egui::TextEdit::singleline(&mut s.name).hint_text(tr("name", "Name")).desired_width(150.0));
        });
    }
    let ops = a.editor.project().operations.clone();
    let same = sel.iter().all(|x| x.operation == first.operation);
    egui::Grid::new("common").num_columns(2).show(ui, |ui| {
        ui.label(tr("operation", "Operation"));
        let t = if !same {
            "—".into()
        } else {
            s.operation.and_then(|o| ops.iter().find(|p| p.id == o)).map_or("—".into(), |o| o.name.clone())
        };
        egui::ComboBox::from_id_salt("shape-op").selected_text(t).show_ui(ui, |ui| {
            for o in &ops {
                if ui
                    .selectable_label(
                        same && s.operation == Some(o.id),
                        RichText::new(&o.name).color(theme::on_page(o.color, ui.visuals().dark_mode)),
                    )
                    .clicked()
                {
                    a.apply(|e| e.assign_operation(o.id));
                }
            }
        });
        ui.end_row();
        ui.label(tr("priority", "Priority"));
        ui.add(egui::DragValue::new(&mut s.priority));
        ui.end_row();
        ui.label(tr("cut-last", "Cut last"));
        ui.checkbox(&mut s.cut_last, "");
        ui.end_row();
        ui.label(tr("locked", "Locked"));
        ui.checkbox(&mut s.locked, "");
        ui.end_row();
    });
    if (s.priority, s.cut_last, s.locked) != (first.priority, first.cut_last, first.locked) {
        let (p0, c0, l0) = (s.priority, s.cut_last, s.locked);
        let was = first.clone();
        a.edit_key("Shape properties", "shape-common", |p, sel| {
            for id in sel.iter() {
                let x = p.find_mut(*id)?;
                if p0 != was.priority {
                    x.priority = p0;
                }
                if c0 != was.cut_last {
                    x.cut_last = c0;
                }
                if l0 != was.locked {
                    x.locked = l0;
                }
            }
            Ok(())
        });
        return;
    }
    if sel.len() == 1 {
        kind(a, &mut s, ui);
        if s != first {
            let locked = first.locked;
            if locked && s.kind != first.kind {
                a.info(tr("is-locked", "This shape is locked"));
            } else {
                a.edit_key("Shape properties", &format!("shape{}", first.id.0), |p, _| {
                    *p.find_mut(first.id)? = s;
                    Ok(())
                });
            }
        }
    } else if sel.iter().all(|x| matches!(x.kind, ShapeKind::Bitmap(_)))
        && let ShapeKind::Bitmap(b) = &first.kind
    {
        let mut st = b.settings.clone();
        image_settings(a, &mut st, ui);
        if st != b.settings {
            a.edit_key("Image settings", "images", |p, sel| {
                for id in sel.iter() {
                    if let ShapeKind::Bitmap(b) = &mut p.find_mut(*id)?.kind {
                        b.settings = st.clone();
                    }
                }
                Ok(())
            });
        }
    }
}
fn len(ui: &mut Ui, u: units::LengthUnit, key: &str, en: &'static str, v: &mut f64, min: f64) {
    let l = tr(key, en);
    ui.label(l.clone());
    Num::new(v).range(min, 1e5).length(u).named(&l).show(ui);
    ui.end_row();
}
fn count(ui: &mut Ui, key: &str, en: &'static str, v: &mut u32, max: u32) {
    ui.label(tr(key, en));
    ui.add(egui::DragValue::new(v).range(1..=max));
    ui.end_row();
}
fn step(ui: &mut Ui, v: &mut i64) {
    ui.label(tr("variable-step", "Serial number step"));
    ui.add(egui::DragValue::new(v));
    ui.end_row();
}
fn check(ui: &mut Ui, key: &str, en: &'static str, v: &mut bool) {
    ui.label(tr(key, en));
    ui.checkbox(v, "");
    ui.end_row();
}
fn kind(a: &mut App, s: &mut Shape, ui: &mut Ui) {
    let u = a.editor.project().units;
    ui.separator();
    match &mut s.kind {
        ShapeKind::Text(t) => text(a, t, ui),
        ShapeKind::Bitmap(b) => {
            if let Some(r) = a.editor.project().resources.get(&b.image) {
                ui.label(&r.name).on_hover_text(r.source_path.as_deref().unwrap_or(""));
            }
            image_settings(a, &mut b.settings, ui);
            ui.horizontal_wrapped(|ui| {
                for id in ["trace", "refresh-image", "replace-image", "unmask", "export-image"] {
                    commands::item(a, ui, id);
                }
            });
        }
        ShapeKind::Model(m) => {
            image_settings(a, &mut m.settings, ui);
            ui.horizontal(|ui| {
                ui.label(tr("turn-model", "Turn"));
                for (v, n) in m.rotation.iter_mut().zip(["X", "Y", "Z"]) {
                    Num::new(v).range(-360.0, 360.0).suffix("°").width(58.0).named(n).show(ui);
                }
            });
            ui.checkbox(&mut m.show_wireframe, tr("wireframe", "Show wireframe"));
        }
        k => {
            egui::Grid::new("kind").num_columns(2).show(ui, |ui| match k {
                ShapeKind::Rect { width, height, radius } => {
                    len(ui, u, "width", "Width", width, 0.001);
                    len(ui, u, "height", "Height", height, 0.001);
                    len(ui, u, "radius", "Corner radius", radius, -1e4);
                }
                ShapeKind::Ellipse { rx, ry } => {
                    let (mut w, mut h) = (*rx * 2.0, *ry * 2.0);
                    len(ui, u, "width", "Width", &mut w, 0.001);
                    len(ui, u, "height", "Height", &mut h, 0.001);
                    (*rx, *ry) = (w / 2.0, h / 2.0);
                }
                ShapeKind::Polygon { radius, sides } => {
                    len(ui, u, "radius-outer", "Radius", radius, 0.001);
                    ui.label(tr("sides", "Sides"));
                    ui.add(egui::DragValue::new(sides).range(3..=500));
                    ui.end_row();
                }
                ShapeKind::Barcode(b) => {
                    ui.label(tr("code", "Code"));
                    egui::ComboBox::from_id_salt("sym").selected_text(taglio_text::barcode::name(b.symbology)).show_ui(ui, |ui| {
                        use Symbology::*;
                        for y in [Qr, DataMatrix, Aztec, Pdf417, Code128, Code39, Code93, Ean13, Ean8, UpcA, Itf, Codabar] {
                            ui.selectable_value(&mut b.symbology, y, taglio_text::barcode::name(y));
                        }
                    });
                    ui.end_row();
                    ui.label(tr("content", "Content"));
                    ui.text_edit_multiline(&mut b.content);
                    ui.end_row();
                    len(ui, u, "width", "Width", &mut b.width, 0.1);
                    if !matches!(b.symbology, Symbology::Qr | Symbology::DataMatrix | Symbology::Aztec) {
                        len(ui, u, "height", "Height", &mut b.height, 0.1);
                        check(ui, "readable", "Text below", &mut b.human_readable);
                    }
                    ui.label(tr("quiet-zone", "Quiet zone (modules)"));
                    ui.add(egui::DragValue::new(&mut b.quiet_zone).range(0..=50));
                    ui.end_row();
                    check(ui, "inverted", "Inverted", &mut b.inverted);
                    step(ui, &mut b.variable_offset);
                }
                ShapeKind::Array(x) => {
                    match &mut x.layout {
                        ArrayLayout::Grid(g) => {
                            count(ui, "columns", "Columns", &mut g.columns, 1000);
                            count(ui, "rows", "Rows", &mut g.rows, 1000);
                            len(ui, u, "spacing-x", "Horizontal spacing", &mut g.spacing_x, -1e4);
                            len(ui, u, "spacing-y", "Vertical spacing", &mut g.spacing_y, -1e4);
                            check(ui, "center-spacing", "Spacing between centres", &mut g.center_spacing);
                            len(ui, u, "shift-x", "Shift odd rows", &mut g.shift_x, -1e4);
                            len(ui, u, "shift-y", "Shift odd columns", &mut g.shift_y, -1e4);
                            check(ui, "reverse-x", "Reverse columns", &mut g.reverse_x);
                            check(ui, "reverse-y", "Reverse rows", &mut g.reverse_y);
                            check(ui, "mirror-x", "Mirror every other column", &mut g.mirror_x);
                            check(ui, "mirror-y", "Mirror every other row", &mut g.mirror_y);
                            ui.label(tr("random-turn", "Random rotation"));
                            Num::new(&mut g.random_rotation).range(0.0, 180.0).suffix("°").show(ui);
                            ui.end_row();
                        }
                        ArrayLayout::Circular { count: n, center, start_deg, sweep_deg, rotate } => {
                            count(ui, "copies", "Copies", n, 1000);
                            len(ui, u, "center-x", "Centre X", &mut center.x, -1e5);
                            len(ui, u, "center-y", "Centre Y", &mut center.y, -1e5);
                            ui.label(tr("start-angle", "Start angle"));
                            Num::new(start_deg).range(-360.0, 360.0).suffix("°").show(ui);
                            ui.end_row();
                            ui.label(tr("sweep", "Total angle"));
                            Num::new(sweep_deg).range(-360.0, 360.0).suffix("°").show(ui);
                            ui.end_row();
                            check(ui, "rotate-copies", "Rotate copies", rotate);
                        }
                        ArrayLayout::AlongPath { count: n, rotate, .. } => {
                            count(ui, "copies", "Copies", n, 5000);
                            check(ui, "rotate-copies", "Rotate copies", rotate);
                        }
                    }
                    step(ui, &mut x.variable_step);
                    if !x.removed.is_empty() {
                        ui.label(format!("{} {}", x.removed.len(), tr("array-removed", "copies left out")));
                        if ui.button(tr("array-restore", "Bring back")).clicked() {
                            x.removed.clear();
                        }
                        ui.end_row();
                    }
                }
                ShapeKind::Path { path } => {
                    ui.label(tr("contours", "contours"));
                    ui.label(format!("{}", path.contours.len()));
                    ui.end_row();
                    ui.label(tr("nodes", "nodes"));
                    ui.label(format!("{}", path.contours.iter().map(|c| c.nodes.len()).sum::<usize>()));
                    ui.end_row();
                    ui.label(tr("length", "Length"));
                    ui.label(format!("{:.2} mm", path.contours.iter().map(|c| c.length()).sum::<f64>()));
                    ui.end_row();
                }
                ShapeKind::Group { children } => {
                    ui.label(format!("{} {}", children.len(), tr("shapes", "shapes")));
                    ui.end_row();
                }
                _ => {}
            });
        }
    }
    if s.backup.is_some() {
        commands::item(a, ui, "restore-source");
    }
}
fn text_defaults(a: &mut App, ui: &mut Ui) {
    if a.tool == Tool::Text {
        ui.separator();
        ui.strong(tr("text-new", "New text"));
        let mut t = a.text_defaults.clone();
        text(a, &mut t, ui);
        a.text_defaults = t;
    }
}
fn text(a: &mut App, t: &mut TextShape, ui: &mut Ui) {
    let u = a.editor.project().units;
    let r = ui.add(egui::TextEdit::multiline(&mut t.text).desired_rows(2).desired_width(f32::INFINITY));
    if std::mem::take(&mut a.focus_text) {
        r.request_focus();
    }
    a.panel.text_focus = r.has_focus();
    egui::Grid::new("text").num_columns(2).show(ui, |ui| {
        ui.label(tr("font", "Font"));
        let engine = a.text.clone();
        egui::ComboBox::from_id_salt("font").width(170.0).height(320.0).selected_text(&t.font).show_ui(ui, |ui| {
            for f in engine.families() {
                ui.selectable_value(&mut t.font, f.clone(), &f);
            }
        });
        ui.end_row();
        ui.label("");
        ui.horizontal(|ui| {
            ui.toggle_value(&mut t.bold, RichText::new("B").strong()).on_hover_text(tr("bold", "Bold"));
            ui.toggle_value(&mut t.italic, RichText::new("I").italics()).on_hover_text(tr("italic", "Italic"));
            ui.toggle_value(&mut t.upper_case, "AA").on_hover_text(tr("upper-case", "Capital letters"));
            ui.toggle_value(&mut t.weld, tr("weld-letters", "Weld")).on_hover_text(tr("weld-hint", "Join overlapping letters"));
        });
        ui.end_row();
        len(ui, u, "text-height", "Letter height", &mut t.height, 0.1);
        for (key, en, v) in
            [("letter-spacing", "Letter spacing", &mut t.letter_spacing), ("line-spacing", "Line spacing", &mut t.line_spacing)]
        {
            ui.label(tr(key, en));
            Num::new(v).range(-500.0, 1000.0).suffix("%").named(en).show(ui);
            ui.end_row();
        }
        ui.label(tr("align", "Alignment"));
        ui.horizontal(|ui| {
            for (v, n) in [(HAlign::Left, "⬅"), (HAlign::Center, "↔"), (HAlign::Right, "➡")] {
                ui.selectable_value(&mut t.h_align, v, n);
            }
            ui.separator();
            for (v, n) in [
                (VAlign::Top, tr("top", "Top")),
                (VAlign::Middle, tr("middle", "Middle")),
                (VAlign::Baseline, tr("baseline", "Base")),
                (VAlign::Bottom, tr("bottom", "Bottom")),
            ] {
                ui.selectable_value(&mut t.v_align, v, n);
            }
        });
        ui.end_row();
        len(ui, u, "bend", "Bend radius (0 is straight)", &mut t.bend_radius, -1e5);
        let mut fit = t.fit_width.is_some();
        check(ui, "fit-width", "Squeeze to width", &mut fit);
        if fit != t.fit_width.is_some() {
            t.fit_width = fit.then_some(50.0);
        }
        if let Some(w) = &mut t.fit_width {
            len(ui, u, "width", "Width", w, 0.1);
        }
        ui.label(tr("variable-offset", "Serial number offset"));
        ui.add(egui::DragValue::new(&mut t.variable_offset));
        ui.end_row();
    });
    if t.on_path.is_some() {
        if ui.button(tr("off-path", "Take off the path")).clicked() {
            t.on_path = None;
        }
    } else if !a.editor.selection().is_empty() {
        let mut others =
            a.editor.project().shapes.iter().filter(|s| matches!(s.kind, ShapeKind::Path { .. } | ShapeKind::Ellipse { .. })).peekable();
        if others.peek().is_some() {
            ui.menu_button(tr("on-path", "Put on a path…"), |ui| {
                let list: Vec<(String, ShapeId)> = others.map(|s| (s.label().to_owned(), s.id)).take(30).collect();
                for (n, id) in list {
                    if ui.button(n).clicked()
                        && let Some(s) = a.editor.project().find(id)
                        && let Ok(p) = a.with_resolver(|r| arrange::world_path(r, s))
                    {
                        let inv = a.editor.selected().first().map_or(Affine::IDENTITY, |s| s.transform.inverse());
                        t.on_path = Some(p.transformed(inv));
                        ui.close();
                    }
                }
            });
        }
    }
    match taglio_text::variables::fields_used(&t.text) {
        Err(e) => {
            ui.colored_label(theme::DANGER, crate::messages::localize(&e.to_string()));
        }
        Ok(f) if !f.is_empty() => {
            ui.weak(tr("variables-hint", "Values come from the panel “Variable text”."));
        }
        Ok(_) => {}
    }
    let now = a.now();
    let ctx = resolve::VariableContext { sources: a.editor.project().variables.clone(), now, offset: 0 };
    for d in a.text.diagnose_resolved(t, &ctx) {
        ui.colored_label(theme::WARN, d);
    }
}
fn image_settings(a: &mut App, s: &mut ImageSettings, ui: &mut Ui) {
    let name = |d: Dither| match d {
        Dither::Threshold => tr("dither-threshold", "Threshold"),
        Dither::Ordered => tr("dither-ordered", "Ordered"),
        Dither::Halftone => tr("dither-halftone", "Halftone"),
        Dither::FloydSteinberg => "Floyd–Steinberg".into(),
        Dither::Jarvis => "Jarvis".into(),
        Dither::Stucki => "Stucki".into(),
        Dither::Atkinson => "Atkinson".into(),
        Dither::Grayscale => tr("dither-gray", "Greyscale (variable power)"),
        Dither::DepthSlices => tr("dither-depth", "Depth in passes"),
    };
    egui::Grid::new("image").num_columns(2).show(ui, |ui| {
        ui.label(tr("image-mode", "Picture mode"));
        egui::ComboBox::from_id_salt("dither").selected_text(name(s.dither)).show_ui(ui, |ui| {
            use Dither::*;
            for d in [Threshold, Ordered, Halftone, FloydSteinberg, Jarvis, Stucki, Atkinson, Grayscale, DepthSlices] {
                ui.selectable_value(&mut s.dither, d, name(d));
            }
        });
        ui.end_row();
        for (key, en, v, lo, hi) in [
            ("brightness", "Brightness", &mut s.brightness, -100.0, 100.0),
            ("contrast", "Contrast", &mut s.contrast, -100.0, 100.0),
            ("gamma", "Gamma", &mut s.gamma, 0.1, 5.0),
            ("sharpen", "Sharpen", &mut s.sharpen, 0.0, 500.0),
            ("sharpen-radius", "Sharpen radius", &mut s.sharpen_radius, 0.1, 20.0),
            ("sharpen-threshold", "Sharpen threshold", &mut s.sharpen_threshold, 0.0, 255.0),
        ] {
            ui.label(tr(key, en));
            ui.add(egui::Slider::new(v, lo..=hi));
            ui.end_row();
        }
        if s.dither == Dither::Threshold {
            ui.label(tr("threshold", "Threshold"));
            ui.add(egui::Slider::new(&mut s.threshold, 0..=255));
            ui.end_row();
        }
        if s.dither == Dither::Halftone {
            ui.label(tr("halftone-lpi", "Lines per inch"));
            Num::new(&mut s.halftone_lpi).range(5.0, 300.0).show(ui);
            ui.end_row();
            ui.label(tr("angle", "Angle"));
            Num::new(&mut s.halftone_angle).range(-180.0, 180.0).suffix("°").show(ui);
            ui.end_row();
        }
        check(ui, "negative", "Negative", &mut s.invert);
        check(ui, "pass-through", "Use pixels unchanged", &mut s.pass_through);
    });
    ui.horizontal(|ui| {
        ui.menu_button(tr("image-presets", "Picture presets"), |ui| {
            for (n, v) in a.prefs.image_presets.clone() {
                ui.horizontal(|ui| {
                    if ui.button(&n).clicked() {
                        *s = v;
                        ui.close();
                    }
                    if ui.small_button("×").clicked() {
                        a.prefs.image_presets.remove(&n);
                    }
                });
            }
            ui.separator();
            ui.text_edit_singleline(&mut a.panel.preset_image);
            if ui.add_enabled(!a.panel.preset_image.trim().is_empty(), egui::Button::new(tr("store", "Store"))).clicked() {
                a.prefs.image_presets.insert(std::mem::take(&mut a.panel.preset_image).trim().into(), s.clone());
                ui.close();
            }
        });
        if ui.button(tr("reset", "Reset")).clicked() {
            *s = ImageSettings::default();
        }
    });
}
// ----- libraries
fn materials(a: &mut App, ui: &mut Ui) {
    ui.horizontal(|ui| {
        ui.add(egui::TextEdit::singleline(&mut a.panel.material_query).hint_text(tr("search", "Search")).desired_width(150.0));
        ui.menu_button("⋯", |ui| {
            if ui.button(tr("materials-import", "Import library…")).clicked()
                && let Some(p) = rfd::FileDialog::new().add_filter("Taglio", &[taglio_library::materials::EXTENSION]).pick_file()
            {
                match taglio_library::materials::MaterialLibrary::load(&p) {
                    Ok(Some(l)) => {
                        let m = taglio_library::materials::Merge::new(None, a.materials.clone(), l.value);
                        // Conflicts keep both versions, so that nothing is lost.
                        let r = m.apply_all(taglio_library::materials::Resolution::KeepBoth);
                        if let Some(l) = a.report(r) {
                            a.materials = l;
                            a.save_materials();
                            a.info(tr("materials-imported", "Library imported. Where both had different versions, both were kept."));
                        }
                    }
                    Ok(None) => a.error(tr("file-missing", "The file does not exist")),
                    Err(e) => a.error(e.to_string()),
                }
            }
            if ui.button(tr("materials-export", "Export library…")).clicked()
                && let Some(p) =
                    rfd::FileDialog::new().set_file_name(format!("materials.{}", taglio_library::materials::EXTENSION)).save_file()
            {
                let r = a.materials.save(&p);
                a.report(r);
            }
        });
    });
    let lib = a.materials.clone();
    let hits: BTreeSet<_> = lib.search(&a.panel.material_query).iter().map(|h| (h.material.id, h.preset.map(|p| p.id))).collect();
    let op = a.current_op;
    let mut dirty = false;
    let all = a.panel.material_query.trim().is_empty();
    for m in lib.materials.iter().filter(|m| all || hits.iter().any(|h| h.0 == m.id)) {
        let t = m.info.thickness.map_or(m.info.name.clone(), |t| format!("{} · {t} mm", m.info.name));
        egui::CollapsingHeader::new(t).id_salt(m.id.0).default_open(lib.materials.len() < 6).show(ui, |ui| {
            for p in &m.presets {
                ui.horizontal(|ui| {
                    ui.label(&p.name).on_hover_text(
                        p.layers
                            .iter()
                            .map(|l| format!("{}: {:.0} mm/s, {:.0} %", mode_name(l.mode), l.speed.0, l.max_power.0))
                            .collect::<Vec<_>>()
                            .join("\n"),
                    );
                    if ui
                        .add_enabled(op.is_some(), egui::Button::new(tr("use", "Use")).small())
                        .on_hover_text(tr("use-hint", "Put into the current operation and keep the link"))
                        .clicked()
                        && let Some(o) = op
                    {
                        let mut r = Ok(());
                        a.edit("Use preset", |q, _| {
                            r = lib.link(q.operation_mut(o)?, p.id);
                            Ok(())
                        });
                        a.report(r);
                    }
                    if ui.small_button("+").on_hover_text(tr("duplicate", "Duplicate")).clicked() {
                        let r = a.materials.duplicate_preset(p.id);
                        dirty |= a.report(r).is_some();
                    }
                    if ui.small_button("×").on_hover_text(tr("delete", "Delete")).clicked() {
                        let r = a.materials.remove_preset(p.id);
                        dirty |= a.report(r).is_some();
                    }
                });
            }
            ui.horizontal(|ui| {
                ui.add(
                    egui::TextEdit::singleline(&mut a.panel.preset_name).hint_text(tr("preset-name", "Preset name")).desired_width(110.0),
                );
                let ok = op.is_some() && !a.panel.preset_name.trim().is_empty();
                if ui.add_enabled(ok, egui::Button::new(tr("preset-store", "Store current operation")).small()).clicked()
                    && let Some(o) = op
                {
                    let n = std::mem::take(&mut a.panel.preset_name);
                    let mut l = a.materials.clone();
                    let mut r = Ok(());
                    a.edit("Store preset", |q, _| {
                        r = l.create_preset_from(q.operation_mut(o)?, m.id, n.trim()).map(|_| ());
                        Ok(())
                    });
                    if a.report(r).is_some() {
                        a.materials = l;
                        dirty = true;
                    }
                }
                if ui
                    .add_enabled(m.presets.is_empty(), egui::Button::new("×").small())
                    .on_hover_text(tr("material-delete", "Delete material"))
                    .on_disabled_hover_text(tr("material-full", "Delete its presets first"))
                    .clicked()
                {
                    let r = a.materials.remove_material(m.id);
                    dirty |= a.report(r).is_some();
                }
            });
        });
    }
    ui.separator();
    ui.horizontal(|ui| {
        ui.add(egui::TextEdit::singleline(&mut a.panel.material_name).hint_text(tr("material-name", "New material")).desired_width(110.0));
        Num::new(&mut a.panel.material_thickness)
            .range(0.0, 1000.0)
            .suffix("mm")
            .width(70.0)
            .named("thickness")
            .show(ui)
            .on_hover_text(tr("thickness", "Material thickness"));
        if ui.add_enabled(!a.panel.material_name.trim().is_empty(), egui::Button::new(tr("add", "Add"))).clicked() {
            let t = a.panel.material_thickness;
            let r = a.materials.add_material(MaterialInfo::new(a.panel.material_name.trim(), (t > 0.0).then_some(t)));
            if let Some(id) = a.report(r) {
                a.panel.material = Some(id);
                a.panel.material_name.clear();
                dirty = true;
            }
        }
    });
    if dirty {
        a.save_materials();
    }
}
fn art(a: &mut App, ui: &mut Ui) {
    ui.horizontal(|ui| {
        ui.add(egui::TextEdit::singleline(&mut a.panel.art_query).hint_text(tr("search", "Search")).desired_width(130.0));
        if ui.button(tr("art-open", "Open…")).clicked()
            && let Some(p) = rfd::FileDialog::new().add_filter("Taglio art", &["taglio-art"]).pick_file()
        {
            open_art(a, &p);
        }
        if ui.button(tr("art-new", "New…")).clicked()
            && let Some(p) = rfd::FileDialog::new().set_file_name("library.taglio-art").save_file()
        {
            let mut l = taglio_library::art::ArtLibrary::new(crate::app::file_stem(Some(&p)));
            let r = l.save_as(&p);
            if a.report(r).is_some() {
                open_art(a, &p);
            }
        }
    });
    let n = a.art.libraries.len();
    if n == 0 {
        ui.weak(tr("art-none", "Open or create a library to keep artwork for reuse."));
        return;
    }
    let found: Vec<(usize, taglio_library::art::ArtItem)> =
        a.art.filter(&a.panel.art_query, &BTreeSet::new()).into_iter().map(|(i, x)| (i, x.clone())).collect();
    let mut save = None;
    ui.horizontal_wrapped(|ui| {
        for (lib, x) in &found {
            ui.allocate_ui(vec2(84.0, 104.0), |ui| {
                ui.vertical_centered(|ui| {
                    if !a.art_textures.contains_key(&x.id.0)
                        && let Some(f) = x.thumbnail.as_ref().and_then(|t| taglio_camera::Frame::decode(t).ok())
                    {
                        let img = egui::ColorImage::from_rgb([f.width as usize, f.height as usize], &f.rgb);
                        a.art_textures.insert(x.id.0, a.ctx.load_texture("art", img, Default::default()));
                    }
                    let r = match a.art_textures.get(&x.id.0) {
                        Some(t) => ui.add(egui::Image::new((t.id(), vec2(72.0, 72.0))).sense(egui::Sense::click())),
                        None => ui.add_sized([72.0, 72.0], egui::Button::new("▦")),
                    };
                    let r = r.on_hover_text(format!("{}\n{}", x.name, x.tags.iter().cloned().collect::<Vec<_>>().join(", ")));
                    if r.clicked() {
                        let c = a.editor.project().workspace_rect().center();
                        let b = art_bounds(a, &x.fragment);
                        let d = (c.x - b.x, c.y - b.y);
                        a.edit("Insert artwork", |p, sel| {
                            *sel = taglio_library::art::insert_fragment(&x.fragment, p, d, Default::default()).into_iter().collect();
                            Ok(())
                        });
                    }
                    r.context_menu(|ui| {
                        if ui.button(tr("delete", "Delete")).clicked() {
                            let r = a.art.libraries[*lib].delete(x.id);
                            a.report(r);
                            save = Some(*lib);
                            ui.close();
                        }
                    });
                    ui.add(egui::Label::new(RichText::new(&x.name).small()).truncate());
                })
            });
        }
    });
    ui.separator();
    ui.horizontal_wrapped(|ui| {
        ui.add(egui::TextEdit::singleline(&mut a.panel.art_name).hint_text(tr("name", "Name")).desired_width(90.0));
        ui.add(egui::TextEdit::singleline(&mut a.panel.art_tags).hint_text(tr("tags", "Tags, with commas")).desired_width(110.0));
        let ok = !a.editor.selection().is_empty() && !a.panel.art_name.trim().is_empty();
        if ui.add_enabled(ok, egui::Button::new(tr("art-add", "Add selection"))).clicked() {
            let f = taglio_library::art::fragment(a.editor.project(), a.editor.selection());
            let tags: Vec<String> = a.panel.art_tags.split(',').map(|t| t.trim().to_owned()).filter(|t| !t.is_empty()).collect();
            let t = thumbnail(a);
            let r = a.art.libraries[n - 1].add(a.panel.art_name.trim(), f, t, tags);
            if a.report(r).is_some() {
                a.panel.art_name.clear();
                save = Some(n - 1);
            }
        }
    });
    let mut close = None;
    for (i, l) in a.art.libraries.iter().enumerate() {
        ui.horizontal(|ui| {
            ui.label(format!("{} ({})", l.name, l.items().len()));
            if ui.small_button(tr("close", "Close")).clicked() {
                close = Some(i);
            }
        });
    }
    if let Some(i) = save {
        let r = a.art.libraries[i].save();
        a.report(r);
    }
    if let Some(i) = close {
        let path = a.art.libraries[i].path().map(std::path::Path::to_path_buf);
        let r = a.art.close(i);
        if a.report(r).is_some() {
            a.prefs.paths.art_libraries.retain(|p| Some(p) != path.as_ref());
        }
    }
}
fn open_art(a: &mut App, p: &std::path::Path) {
    let r = a.art.open(p);
    if let Some((_, w)) = a.report(r) {
        w.into_iter().for_each(|w| a.toast(Level::Warn, w));
        if !a.prefs.paths.art_libraries.iter().any(|q| q == p) {
            a.prefs.paths.art_libraries.push(p.into());
        }
    }
}
fn art_bounds(a: &App, p: &Project) -> Point {
    let now = a.now();
    let r = resolve::Resolver::new(&*a.text, p, &now);
    geometry::union_bounds(p.shapes.iter().map(|s| r.bounds(s))).map_or(Point::ZERO, |b| b.center())
}
/// A small black on white picture of the selection.
fn thumbnail(a: &App) -> Option<Vec<u8>> {
    let mut path = geometry::PathData::default();
    for s in a.editor.selected() {
        if let Ok(p) = a.with_resolver(|r| arrange::world_path(r, s)) {
            path.contours.extend(p.contours);
        }
    }
    let b = path.bounds()?;
    let outline = geometry::boolean::stroke(&path, b.width().max(b.height()) / 60.0, geometry::boolean::Join::Round, 0.05).ok()?;
    let dpi = 144.0 / (b.width().max(b.height()).max(0.1) / 25.4);
    let (s, _) = taglio_raster::rasterize_path(&outline, dpi, true, &mut |_| true).ok()?;
    taglio_raster::encode_png(&s).ok()
}
// ----- project settings
fn variables(a: &mut App, ui: &mut Ui) {
    let p = a.editor.project().clone();
    let mut v = p.variables.clone();
    egui::Grid::new("vars").num_columns(2).show(ui, |ui| {
        for (key, en, x) in [
            ("serial-start", "First number", &mut v.start),
            ("serial-current", "Current number", &mut v.current),
            ("serial-increment", "Increment", &mut v.increment),
        ] {
            ui.label(tr(key, en));
            ui.add(egui::DragValue::new(x));
            ui.end_row();
        }
        let mut on = v.end.is_some();
        check(ui, "serial-limit", "Last number", &mut on);
        if on != v.end.is_some() {
            v.end = on.then_some(v.start + 999);
        }
        if let Some(e) = &mut v.end {
            ui.label("");
            ui.add(egui::DragValue::new(e));
            ui.end_row();
        }
        check(ui, "auto-advance", "Advance after each finished job", &mut v.auto_advance);
    });
    ui.horizontal(|ui| {
        if ui.button(tr("serial-back", "Back")).clicked() {
            v.current -= v.increment;
        }
        if ui.button(tr("serial-next", "Next")).clicked() {
            v = taglio_text::variables::advance(&v, 1);
        }
        if ui.button(tr("reset", "Reset")).clicked() {
            v.current = v.start;
        }
    });
    ui.separator();
    ui.checkbox(&mut a.panel.csv_header, tr("csv-header", "The first line contains the column names"));
    ui.horizontal(|ui| {
        if ui.button(tr("csv-load", "Load CSV…")).clicked()
            && let Some(f) = rfd::FileDialog::new().add_filter("CSV", &["csv", "tsv", "txt"]).pick_file()
        {
            let name = f.file_name().unwrap_or_default().to_string_lossy().into_owned();
            let r = std::fs::read(&f)
                .map_err(|e| e.to_string())
                .and_then(|b| taglio_text::variables::load_csv(&name, &b, a.panel.csv_header, None).map_err(|e| e.to_string()));
            if let Some(t) = a.report(r) {
                v.csv = Some(t);
            }
        }
        if v.csv.is_some() && ui.button(tr("csv-remove", "Remove")).clicked() {
            v.csv = None;
        }
    });
    if let Some(t) = &v.csv {
        ui.label(format!("{}: {} × {}", t.name, t.rows.len(), t.rows.first().map_or(0, Vec::len)));
        ui.weak(t.header.iter().map(|h| format!("{{csv:{h}}}")).collect::<Vec<_>>().join(" "));
    }
    ui.separator();
    ui.weak(format!(
        "{} {}",
        tr("variables-help", "In texts and codes:"),
        "{serial:04}, {date:%d/%m/%Y}, {date+30}, {time:%H:%M}, {csv:Name}"
    ));
    // What the next parts will say.
    let mut texts: Vec<(String, i64)> = vec![];
    for s in &p.shapes {
        s.walk(&mut |s| match &s.kind {
            ShapeKind::Text(t) if t.text.contains('{') => texts.push((t.text.clone(), t.variable_offset)),
            ShapeKind::Barcode(b) if b.content.contains('{') => texts.push((b.content.clone(), b.variable_offset)),
            _ => {}
        });
    }
    texts.truncate(6);
    if !texts.is_empty() {
        let now = a.now();
        let list: Vec<(&str, i64)> = texts.iter().map(|t| (t.0.as_str(), t.1)).collect();
        egui::Grid::new("vars-preview").striped(true).show(ui, |ui| {
            for row in taglio_text::variables::preview(&resolve::VariableContext { sources: v.clone(), now, offset: 0 }, &list, 8) {
                for c in row {
                    match c {
                        Ok(t) => {
                            ui.label(t);
                        }
                        Err(e) => {
                            ui.colored_label(theme::DANGER, crate::messages::localize(&e.to_string()));
                        }
                    }
                }
                ui.end_row();
            }
        });
    }
    if v != p.variables {
        a.edit_key("Variable text", "vars", |p, _| {
            p.variables = v;
            Ok(())
        });
    }
}
fn optimization(a: &mut App, ui: &mut Ui) {
    let old = a.editor.project().optimization.clone();
    let mut o = old.clone();
    ui.label(tr("order-by", "Order by"));
    let name = |r: OrderRule| match r {
        OrderRule::Operation => tr("operation", "Operation"),
        OrderRule::Group => tr("group", "Group"),
        OrderRule::Priority => tr("priority", "Priority"),
    };
    let mut act = None;
    for (i, r) in o.order.iter().enumerate() {
        ui.horizontal(|ui| {
            ui.label(format!("{}. {}", i + 1, name(*r)));
            if ui.add_enabled(i > 0, egui::Button::new("⏶").small()).clicked() {
                act = Some((i, false));
            }
            if ui.small_button("×").clicked() {
                act = Some((i, true));
            }
        });
    }
    match act {
        Some((i, true)) => {
            o.order.remove(i);
        }
        Some((i, false)) => o.order.swap(i, i - 1),
        None => {}
    }
    ui.horizontal(|ui| {
        for r in [OrderRule::Operation, OrderRule::Group, OrderRule::Priority] {
            if !o.order.contains(&r) && ui.small_button(format!("+ {}", name(r))).clicked() {
                o.order.push(r);
            }
        }
    });
    ui.checkbox(&mut o.inner_first, tr("inner-first", "Inner contours first"));
    ui.checkbox(&mut o.reduce_travel, tr("reduce-travel", "Shorten travel moves"));
    ui.checkbox(&mut o.choose_start, tr("choose-start", "Choose the best start point"));
    ui.checkbox(&mut o.choose_direction, tr("choose-direction", "Choose the best direction"));
    ui.checkbox(&mut o.remove_overlaps, tr("remove-overlaps", "Cut overlapping lines once"));
    ui.checkbox(&mut o.keep_arcs, tr("keep-arcs", "Send arcs as arcs"));
    egui::Grid::new("opt").num_columns(2).show(ui, |ui| {
        ui.label(tr("heat", "Spread heat"));
        ui.add(egui::Slider::new(&mut o.score_heat, 0.0..=1.0));
        ui.end_row();
        ui.label(tr("overlap-tolerance", "Overlap tolerance"));
        Num::new(&mut o.overlap_tolerance).range(0.001, 1.0).decimals(3).suffix("mm").show(ui);
        ui.end_row();
        ui.label(tr("curve-tolerance", "Curve precision"));
        Num::new(&mut o.curve_tolerance).range(0.001, 1.0).decimals(3).suffix("mm").show(ui);
        ui.end_row();
        let mut h = a.editor.project().material_height;
        ui.label(tr("material-height", "Material height"));
        if Num::new(&mut h).range(0.0, 1000.0).suffix("mm").show(ui).changed() {
            a.edit_key("Material height", "height", |p, _| {
                p.material_height = h;
                Ok(())
            });
        }
        ui.end_row();
    });
    if o != old {
        a.edit_key("Cut order", "opt", |p, _| {
            p.optimization = o;
            Ok(())
        });
    }
}
fn rotary(a: &mut App, ui: &mut Ui) {
    let old = a.editor.project().rotary.clone();
    let mut r = old.clone();
    ui.checkbox(&mut r.enabled, tr("rotary-on", "Use the rotary attachment"));
    egui::Grid::new("rotary").num_columns(2).show(ui, |ui| {
        ui.label(tr("rotary-kind", "Type"));
        ui.horizontal(|ui| {
            ui.selectable_value(&mut r.kind, RotaryKind::Chuck, tr("chuck", "Chuck"));
            ui.selectable_value(&mut r.kind, RotaryKind::Roller, tr("roller", "Roller"));
        });
        ui.end_row();
        ui.label(tr("feeder-axis-name", "Axis"));
        ui.horizontal(|ui| {
            for x in [Axis::X, Axis::Y, Axis::Z, Axis::A] {
                ui.selectable_value(&mut r.axis, x, format!("{x:?}"));
            }
        });
        ui.end_row();
        for (key, en, v) in [
            ("object-diameter", "Object diameter", &mut r.object_diameter),
            ("roller-diameter", "Roller diameter", &mut r.roller_diameter),
            ("units-turn", "Axis distance per turn", &mut r.units_per_turn),
        ] {
            ui.label(tr(key, en));
            Num::new(v).range(0.1, 100_000.0).suffix("mm").named(en).show(ui);
            ui.end_row();
        }
        ui.label(tr("circumference", "Circumference"));
        ui.horizontal(|ui| {
            let mut c = r.object_diameter * std::f64::consts::PI;
            if Num::new(&mut c).range(0.3, 100_000.0).suffix("mm").named("circumference").show(ui).changed() {
                r.object_diameter = c / std::f64::consts::PI;
            }
        });
        ui.end_row();
        check(ui, "rotary-mirror", "Reverse direction of rotation", &mut r.mirror);
        let mut t = r.taper_diameter.is_some();
        check(ui, "rotary-taper", "Conical object", &mut t);
        if t != r.taper_diameter.is_some() {
            r.taper_diameter = t.then_some(r.object_diameter * 0.8);
        }
        if let Some(d) = &mut r.taper_diameter {
            ui.label(tr("d-top", "Diameter at the top"));
            Num::new(d).range(0.1, 10_000.0).suffix("mm").named("taper").show(ui);
            ui.end_row();
        }
        if r.axis == Axis::Z {
            check(ui, "cylinder", "Correct the curved surface (fixed head)", &mut r.cylinder_correction);
            if r.cylinder_correction {
                let mut h = r.lens_height.unwrap_or(150.0);
                ui.label(tr("lens-height", "Distance from the scan head"));
                Num::new(&mut h).range(1.0, 5000.0).suffix("mm").named("lens-height").show(ui);
                r.lens_height = Some(h);
                ui.end_row();
            }
            r.slice = r.slice.or(Some(1.0));
        } else {
            r.cylinder_correction = false;
        }
        let mut s = r.slice.is_some();
        check(ui, "slices", "Turn in steps", &mut s);
        if s != r.slice.is_some() {
            r.slice = s.then_some(1.0);
        }
        if let Some(d) = &mut r.slice {
            ui.label(tr("slice-width", "Step width"));
            Num::new(d).range(0.05, 500.0).suffix("mm").named("slice").show(ui);
            ui.end_row();
        }
    });
    if r.enabled {
        let ids: Vec<_> = a.editor.project().shapes.iter().filter(|s| s.visible).map(|s| s.id).collect();
        let around = a.scene.bounds(ids).map_or(0.0, |b| if r.axis == Axis::X { b.width() } else { b.height() });
        for d in taglio_production::rotary::validate(&r, around) {
            ui.colored_label(
                if d.severity == plan::Severity::Error { theme::DANGER } else { theme::WARN },
                format!("{} {}", crate::messages::localize(&d.message), crate::messages::localize(&d.remedy)),
            );
        }
        if r.axis == Axis::Z {
            ui.weak(tr(
                "rotary-z",
                "For heads that mark without moving the object: a strip is marked under the middle of the lens, then the Z axis turns the object. The present position belongs to the middle of the work area.",
            ));
        }
        wrapped(a, &r, ui);
        ui.weak(tr("rotary-warning", "Do not home the machine while the rotary is connected in place of an axis."));
        ui.horizontal(|ui| {
            let why = crate::machine::why_not_ready(a);
            let one = r.units_per_turn;
            if ui
                .add_enabled(why.is_none(), egui::Button::new(tr("rotary-test", "Turn once and back")))
                .on_disabled_hover_text(why.unwrap_or_default())
                .on_hover_text(tr("rotary-test-hint", "The object must return to the same place"))
                .clicked()
            {
                crate::production::rotary_test(a, r.axis, one);
            }
            commands::item(a, ui, "taper");
        });
    }
    if r != old {
        a.edit_key("Rotary", "rotary", |p, _| {
            p.rotary = r;
            Ok(())
        });
    }
}
/// The artwork on the object. Dragging turns it.
fn wrapped(a: &App, r: &taglio_document::RotarySettings, ui: &mut Ui) {
    use taglio_production::rotary::RotaryView;
    let leaves: Vec<_> =
        a.editor.project().shapes.iter().filter(|s| s.visible).filter_map(|s| a.scene.get(s.id)).flat_map(|s| &s.leaves).collect();
    let Some(b) = taglio_document::geometry::union_bounds(leaves.iter().map(|l| Some(l.bounds))) else { return };
    let along = if r.axis == Axis::X { b.height() } else { b.width() };
    let room =
        (along * 0.1).max(r.object_diameter * 0.1).max(((r.taper_diameter.unwrap_or(0.0) - r.object_diameter).abs() - along) / 2.0 + 1.0);
    let area = b.inflate(room, room);
    let Ok(v) = RotaryView::new(r, area) else { return };
    let (resp, p) = ui.allocate_painter(egui::vec2(ui.available_width(), 150.0), egui::Sense::drag());
    let resp = resp.on_hover_text(tr("rotary-view", "How the artwork lies on the object. Drag to turn it."));
    let id = ui.scope_id().with("rotary-view");
    let turn = ui.data(|d| d.get_temp::<f32>(id)).unwrap_or(0.0) + resp.drag_delta().y / 60.0;
    ui.data_mut(|d| d.insert_temp(id, turn));
    p.rect_filled(resp.rect, 4.0, theme::canvas(ui.visuals().dark_mode).page);
    let (u0, u1) = if r.axis == Axis::X { (area.y0, area.y1) } else { (area.x0, area.x1) };
    let widest = r.object_diameter.max(r.taper_diameter.unwrap_or(0.0));
    let k = (f64::from(resp.rect.width() - 20.0) / (u1 - u0 + widest * 0.3)).min(f64::from(resp.rect.height() - 16.0) / widest);
    let c = resp.rect.center();
    let (sin, cos) = f64::from(turn).sin_cos();
    // Seen from the front, slightly from the end: circles become narrow ellipses.
    let project = |q: [f64; 3]| {
        let (side, up) = (q[1] * cos + q[2] * sin, q[2] * cos - q[1] * sin);
        (c + egui::vec2(((q[0] - (u0 + u1) / 2.0 + up * 0.15) * k) as f32, (-side * k) as f32), up > 0.0)
    };
    let edge = egui::Stroke::new(1.0, ui.visuals().weak_text_color());
    let (r0, r1) = (r.object_diameter / 2.0, r.taper_diameter.unwrap_or(r.object_diameter) / 2.0);
    let ring = |u: f64, r: f64, i: usize| project_flat(c, k, (u0 + u1) / 2.0, u, r, i);
    for (u, r) in [(u0, r0), (u1, r1)] {
        p.add(egui::Shape::closed_line((0..48).map(|i| ring(u, r, i)).collect(), edge));
    }
    for i in [12, 36] {
        p.line_segment([ring(u0, r0, i), ring(u1, r1, i)], edge);
    }
    let ink = egui::Stroke::new(1.2, ui.visuals().strong_text_color());
    let hidden = egui::Stroke::new(0.6, ui.visuals().weak_text_color().gamma_multiply(0.4));
    // A view this small needs no more; huge drawings must not slow the panel down.
    let mut budget = 40_000usize;
    for l in leaves.iter().flat_map(|l| &l.lines) {
        let ends = l.pts.iter().copied().chain(l.closed.then(|| l.pts[0]));
        let mut last: Option<Point> = None;
        for q in ends {
            if let Some(o) = last {
                let n = (o.distance(q) / (widest * 0.05)).ceil().clamp(1.0, 200.0) as usize;
                budget = budget.saturating_sub(n);
                if budget == 0 {
                    return;
                }
                for i in 0..n {
                    let (x, y) = (project(v.wrap(o.lerp(q, i as f64 / n as f64))), project(v.wrap(o.lerp(q, (i + 1) as f64 / n as f64))));
                    p.line_segment([x.0, y.0], if x.1 && y.1 { ink } else { hidden });
                }
            }
            last = Some(q);
        }
    }
}
/// Point `i` of 48 on the end of the object.
fn project_flat(c: egui::Pos2, k: f64, middle: f64, u: f64, r: f64, i: usize) -> egui::Pos2 {
    let (s, up) = (i as f64 / 48.0 * std::f64::consts::TAU).sin_cos();
    c + egui::vec2(((u - middle + r * up * 0.15) * k) as f32, (-r * s * k) as f32)
}
fn print_cut(a: &mut App, ui: &mut Ui) {
    let old = a.editor.project().print_and_cut.clone();
    let mut p = old.clone();
    ui.label(tr(
        "pc-text",
        "Print the design with two marks. Then point the laser at each mark: the cut is moved and turned to fit the print.",
    ));
    ui.checkbox(&mut p.enabled, tr("pc-on", "Align the job with the marks"));
    ui.checkbox(&mut p.allow_scaling, tr("pc-scale", "Also correct the size"));
    let c = a.editor.selection().iter().copied().collect::<Vec<_>>();
    let center = a.scene.bounds(c).map(|b| b.center());
    let laser = a.machine.position_xy().filter(|x| x.1).map(|x| a.device().to_machine().inverse() * x.0);
    let show = |p: Option<Point>| p.map_or("—".into(), |p| format!("{:.2}, {:.2}", p.x, p.y));
    egui::Grid::new("pc").num_columns(4).striped(true).show(ui, |ui| {
        for i in 0..2 {
            ui.strong(format!("{} {}", tr("pc-mark", "Mark"), i + 1));
            ui.label(show(p.design_targets[i]));
            if ui
                .add_enabled(center.is_some(), egui::Button::new(tr("pc-design", "Selected shape")))
                .on_disabled_hover_text(tr("pc-select", "Select the mark in the design first"))
                .clicked()
            {
                p.design_targets[i] = center;
            }
            ui.end_row();
            ui.label("");
            ui.label(show(p.machine_targets[i]));
            if ui
                .add_enabled(laser.is_some(), egui::Button::new(tr("pc-laser", "Laser is on the mark")))
                .on_disabled_hover_text(tr("why-connect", "Connect to a machine first"))
                .clicked()
            {
                p.machine_targets[i] = laser;
            }
            ui.end_row();
        }
    });
    if p.design_targets.iter().chain(&p.machine_targets).all(Option::is_some) {
        match taglio_camera::print_and_cut::print_and_cut(&p, &Default::default()) {
            Ok(f) => {
                ui.colored_label(
                    theme::SAFE,
                    format!(
                        "{} {:.2}°, {} {:.2} %, {} {:.2} mm",
                        tr("pc-turned", "Turned"),
                        f.rotation_deg,
                        tr("pc-size", "size"),
                        f.measured_scale * 100.0,
                        tr("pc-rest", "difference"),
                        f.residual_mm
                    ),
                );
            }
            Err(e) => {
                ui.colored_label(theme::DANGER, crate::messages::localize(&e.to_string()));
            }
        }
    }
    if ui.button(tr("clear", "Clear")).clicked() {
        p = PrintAndCut { allow_scaling: p.allow_scaling, ..Default::default() };
    }
    if p != old {
        a.edit_key("Print and cut", "pc", |q, _| {
            q.print_and_cut = p;
            Ok(())
        });
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn layouts_contain_the_canvas_and_survive_saving() {
        for b in [true, false] {
            let d = default_layout(b);
            assert!(d.find_tab(&Tab::Canvas).is_some() && d.find_tab(&Tab::Laser).is_some());
            let j = serde_json::to_string(&d).unwrap();
            let e = stored_layout(serde_json::from_str(&j).unwrap()).unwrap();
            assert_eq!(d.iter_all_tabs().count(), e.iter_all_tabs().count());
        }
    }
}
