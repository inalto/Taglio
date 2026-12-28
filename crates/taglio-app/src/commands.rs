//! One registry for every menu entry, toolbar button and shortcut. A command that cannot run now
//! says why instead of silently doing nothing.
use crate::app::{After, App, Level};
use crate::dialogs::{self, Dialog};
use crate::i18n::tr;
use crate::tools::Tool;
use eframe::egui::{self, Ui};
use std::borrow::Cow;
use std::sync::Arc;
use taglio_document::arrange::{Align, Order};
use taglio_document::geometry::boolean::BoolOp;
use taglio_document::geometry::{Affine, edit, hygiene};
use taglio_document::*;

type Why = Option<Cow<'static, str>>;
pub struct Cmd {
    pub id: &'static str,
    pub en: &'static str,
    /// Icon for toolbars, or empty.
    pub icon: &'static str,
    pub keys: &'static [&'static str],
    /// Hidden in beginner mode.
    pub advanced: bool,
    /// Reason why it is not available now.
    pub why: fn(&App) -> Why,
    pub run: fn(&mut App),
}
fn ok(_: &App) -> Why {
    None
}
fn sel(n: usize) -> impl Fn(&App) -> Why {
    move |a| {
        let k = a.editor.selection().len();
        if k == 0 {
            Some(tr("why-select", "Select something first"))
        } else if k < n {
            Some(tr("why-select-more", "Select at least two shapes"))
        } else {
            None
        }
    }
}
fn sel1(a: &App) -> Why {
    sel(1)(a)
}
fn sel2(a: &App) -> Why {
    sel(2)(a)
}
fn sel3(a: &App) -> Why {
    if a.editor.selection().len() < 3 { Some(tr("why-select-three", "Select at least three shapes")) } else { None }
}
fn has_shapes(a: &App) -> Why {
    a.editor.project().shapes.is_empty().then(|| tr("why-empty", "The project is empty"))
}
fn has_op(a: &App) -> Why {
    a.current_op.is_none().then(|| tr("why-operation", "Select an operation first"))
}
fn paths(a: &mut App, label: &'static str, f: impl Fn(&mut taglio_document::geometry::PathData) -> usize, none: Cow<'static, str>) {
    if a.editor.selected().iter().any(|s| !matches!(s.kind, ShapeKind::Path { .. })) {
        a.arrange(|e, r| e.convert_to_paths(r));
    }
    if let Some(n) = a.apply(|e| e.edit_paths(label, |p| Ok(f(p)))) {
        let n: usize = n.iter().sum();
        if n == 0 {
            a.info(none);
        } else {
            a.status = format!("{label}: {n}");
        }
    }
}
/// Returns how many contours changed.
fn overlaps(p: &mut taglio_document::geometry::PathData, tol: f64) -> usize {
    let len = |p: &taglio_document::geometry::PathData| p.contours.iter().map(|c| c.length()).sum::<f64>();
    let before = len(p);
    let items: Vec<_> = p.contours.iter().map(|c| (c.clone(), ())).collect();
    let q = taglio_document::geometry::PathData { contours: hygiene::remove_overlaps(&items, tol).into_iter().map(|c| c.0).collect() };
    if before - len(&q) <= tol {
        return 0;
    }
    let n = p.contours.len().abs_diff(q.contours.len()).max(1);
    *p = q;
    n
}
fn flip(a: &mut App, h: bool) {
    if let Some(b) = a.scene.bounds(a.editor.selection().iter().copied()) {
        let c = b.center().to_vec2();
        let m = if h { Affine::FLIP_X } else { Affine::FLIP_Y };
        a.apply(|e| e.transform_selection(Affine::translate(c) * m * Affine::translate(-c), "Flip", None));
    }
}
fn rotate(a: &mut App, deg: f64) {
    if let Some(b) = a.scene.bounds(a.editor.selection().iter().copied()) {
        a.apply(|e| e.transform_selection(Affine::rotate_about(deg.to_radians(), b.center()), "Rotate", None));
    }
}
fn to_page(a: &mut App, col: u8, row: u8) {
    a.arrange(|e, r| e.move_to_page(r, Anchor { col, row }));
}
macro_rules! cmds {
    ($($id:literal, $en:literal, $icon:literal, [$($k:literal),*], $adv:literal, $why:expr, $run:expr;)*) => {
        &[$(Cmd { id: $id, en: $en, icon: $icon, keys: &[$($k),*], advanced: $adv, why: $why, run: $run }),*]
    };
}
pub static ALL: &[Cmd] = cmds! {
    "new", "New", "new", ["Mod+N"], false, ok, |a| a.guard(After::New);
    "new-window", "New window", "", ["Mod+Shift+N"], true, ok, new_window;
    "open", "Open…", "open", ["Mod+O"], false, ok, |a| a.guard(After::OpenDialog);
    "save", "Save", "save", ["Mod+S"], false, ok, |a| a.save(false, None);
    "save-as", "Save as…", "", ["Mod+Shift+S"], false, ok, |a| a.save(true, None);
    "import", "Import…", "import", ["Mod+I"], false, ok, dialogs::import;
    "export", "Export design…", "export", ["Mod+E"], false, has_shapes, dialogs::export;
    "export-image", "Export processed image…", "", [], true, one_image, dialogs::export_image;
    "export-gcode", "Export G-code…", "", ["Mod+Shift+G"], false, has_shapes, |a| crate::machine::export_job(a);
    "print", "Print…", "", ["Mod+P"], true, has_shapes, |a| a.dialog = Some(Dialog::Print(Default::default()));
    "backups", "Backups and recovery…", "", [], false, ok, |a| a.dialog = Some(Dialog::Recovery(None));
    "quit", "Quit", "", ["Mod+Q"], false, ok, |a| a.guard(After::Quit);
    "undo", "Undo", "undo", ["Mod+Z"], false, |a| a.editor.undo_label().is_none().then(|| tr("why-undo", "Nothing to undo")), |a| { a.editor.undo(); };
    "redo", "Redo", "redo", ["Mod+Shift+Z", "Mod+Y"], false, |a| a.editor.redo_label().is_none().then(|| tr("why-redo", "Nothing to redo")), |a| { a.editor.redo(); };
    "cut", "Cut", "", ["Mod+X"], false, sel1, |a| { a.clip = Some(a.editor.copy()); a.apply(|e| e.delete_selected()); };
    "copy", "Copy", "", ["Mod+C"], false, sel1, |a| a.clip = Some(a.editor.copy());
    "paste", "Paste", "", ["Mod+V"], false, has_clip, |a| paste(a, false);
    "paste-in-place", "Paste in place", "", ["Mod+Shift+V"], false, has_clip, |a| paste(a, true);
    "duplicate", "Duplicate", "", ["Mod+D"], false, sel1, |a| { a.apply(|e| e.duplicate()); };
    "delete", "Delete", "trash", ["Delete", "Backspace"], false, sel1, |a| { a.apply(|e| e.delete_selected()); };
    "select-all", "Select all", "", ["Mod+A"], false, has_shapes, |a| a.editor.select_all();
    "select-invert", "Invert selection", "", ["Mod+Shift+I"], false, has_shapes, |a| a.editor.invert_selection();
    "select-operation", "Select shapes of this operation", "", [], false, has_op, |a| if let Some(o) = a.current_op { a.editor.select_operation(o) };
    "select-open-fills", "Select open shapes set to fill", "", [], true, has_shapes, |a| { a.arrange(|e, r| { e.select_open_fills(r); Ok(()) }); if a.editor.selection().is_empty() { a.info(tr("no-open-fills", "There are no open shapes in fill operations.")) } };
    "select-contained", "Select contained shapes", "", [], true, sel1, |a| { a.arrange(|e, r| { e.select_contained(r); Ok(()) }); };
    "select-smaller", "Select shapes smaller than this", "", [], true, sel1, |a| { a.arrange(|e, r| e.select_smaller(r)); };
    "to-path", "Convert to path", "", ["Mod+Shift+P"], false, sel1, |a| { a.arrange(|e, r| e.convert_to_paths(r)); };
    "to-bitmap", "Convert to image…", "", [], true, sel1, |a| a.dialog = Some(dialogs::to_bitmap_form());
    "restore-source", "Restore editable source", "", [], true, has_backup, restore_source;
    "break-apart", "Break apart", "", ["Alt+B"], true, sel1, |a| { a.arrange(|e, r| e.break_apart(r)); };
    "explode", "Break into segments", "", [], true, sel1, |a| paths(a, "Break into segments", |p| { let n = p.contours.len(); *p = edit::explode(p); p.contours.len() - n.min(p.contours.len()) }, tr("explode-none", "Nothing to break up"));
    "close-paths", "Close paths", "", [], true, sel1, |a| paths(a, "Close paths", |p| hygiene::close_paths(p, Some(0.05)), tr("close-none", "No path has ends that nearly touch. Use Close paths with tolerance."));
    "close-tolerance", "Close paths with tolerance…", "", [], true, sel1, |a| a.dialog = Some(dialogs::close_form());
    "auto-join", "Join touching paths", "", ["Alt+J"], false, sel1, |a| if let Some(n) = a.arrange(|e, r| e.join_paths(r, 0.05)) { a.status = format!("{} {n}", tr("joined", "Joined ends:")) };
    "simplify", "Smooth and simplify…", "", [], true, sel1, |a| a.dialog = Some(dialogs::simplify_form());
    "recover-arcs", "Recognise arcs and lines", "", [], true, sel1, |a| paths(a, "Recognise arcs", |p| hygiene::recover_arcs(p, 0.02), tr("arcs-none", "No arcs were recognised"));
    "duplicates", "Delete duplicates", "", ["Alt+D"], false, has_shapes, |a| if let Some(n) = a.arrange(|e, r| e.delete_duplicates(r, 0.02)) { a.info(format!("{} {n}", tr("duplicates-removed", "Duplicates removed:"))) };
    "overlaps", "Remove overlapping lines", "", [], true, sel1, |a| paths(a, "Remove overlapping lines", |p| overlaps(p, 0.02), tr("overlaps-none", "There are no overlapping lines"));
    "reverse", "Reverse direction", "", [], true, sel1, |a| paths(a, "Reverse direction", |p| { p.contours.iter_mut().for_each(|c| c.reverse()); p.contours.len() }, "".into());
    "check-fill", "Check fill suitability", "", [], true, sel1, check_fill;
    "group", "Group", "group", ["Mod+G"], false, sel2, |a| { a.apply(|e| e.group()); };
    "ungroup", "Ungroup", "ungroup", ["Mod+U"], false, sel1, |a| { a.apply(|e| e.ungroup()); };
    "auto-group", "Group by containment", "", [], true, has_shapes, |a| { a.arrange(|e, r| e.auto_group(r)); };
    "forward", "Bring forward", "", ["PageUp"], false, sel1, |a| { a.apply(|e| e.reorder(Order::Forward)); };
    "backward", "Send backward", "", ["PageDown"], false, sel1, |a| { a.apply(|e| e.reorder(Order::Backward)); };
    "front", "Bring to front", "", ["Mod+PageUp"], false, sel1, |a| { a.apply(|e| e.reorder(Order::Front)); };
    "back", "Send to back", "", ["Mod+PageDown"], false, sel1, |a| { a.apply(|e| e.reorder(Order::Back)); };
    "align-left", "Align left", "align-left", [], false, sel2, |a| { a.arrange(|e, r| e.align(r, Align::Left, false)); };
    "align-right", "Align right", "align-right", [], false, sel2, |a| { a.arrange(|e, r| e.align(r, Align::Right, false)); };
    "align-top", "Align top", "align-top", [], false, sel2, |a| { a.arrange(|e, r| e.align(r, Align::Top, false)); };
    "align-bottom", "Align bottom", "align-bottom", [], false, sel2, |a| { a.arrange(|e, r| e.align(r, Align::Bottom, false)); };
    "align-h", "Align centres horizontally", "align-h", [], false, sel2, |a| { a.arrange(|e, r| e.align(r, Align::CenterH, false)); };
    "align-v", "Align centres vertically", "align-v", [], false, sel2, |a| { a.arrange(|e, r| e.align(r, Align::CenterV, false)); };
    "align-center", "Align both centres", "center", [], false, sel2, |a| { a.arrange(|e, r| e.align(r, Align::Center, false)); };
    "distribute-h", "Distribute centres horizontally", "", [], true, sel3, |a| { a.arrange(|e, r| e.distribute(r, true, true)); };
    "distribute-v", "Distribute centres vertically", "", [], true, sel3, |a| { a.arrange(|e, r| e.distribute(r, false, true)); };
    "space-h", "Equal gaps horizontally", "", [], true, sel3, |a| { a.arrange(|e, r| e.distribute(r, true, false)); };
    "space-v", "Equal gaps vertically", "", [], true, sel3, |a| { a.arrange(|e, r| e.distribute(r, false, false)); };
    "same-width", "Make same width", "", [], true, sel2, |a| { a.arrange(|e, r| e.same_size(r, true)); };
    "same-height", "Make same height", "", [], true, sel2, |a| { a.arrange(|e, r| e.same_size(r, false)); };
    "together-h", "Move together horizontally", "", [], true, sel2, |a| { a.arrange(|e, r| e.move_together(r, true)); };
    "together-v", "Move together vertically", "", [], true, sel2, |a| { a.arrange(|e, r| e.move_together(r, false)); };
    "page-center", "Move to page centre", "", [], false, sel1, |a| to_page(a, 1, 1);
    "page-bl", "Move to bottom left of page", "", [], false, sel1, |a| to_page(a, 0, 0);
    "page-br", "Move to bottom right of page", "", [], true, sel1, |a| to_page(a, 2, 0);
    "page-tl", "Move to top left of page", "", [], true, sel1, |a| to_page(a, 0, 2);
    "page-tr", "Move to top right of page", "", [], true, sel1, |a| to_page(a, 2, 2);
    "dock-left", "Push left until something is in the way", "", [], true, sel1, |a| dock(a, -1.0, 0.0);
    "dock-right", "Push right until something is in the way", "", [], true, sel1, |a| dock(a, 1.0, 0.0);
    "dock-up", "Push up until something is in the way", "", [], true, sel1, |a| dock(a, 0.0, 1.0);
    "dock-down", "Push down until something is in the way", "", [], true, sel1, |a| dock(a, 0.0, -1.0);
    "flip-h", "Flip horizontally", "flip-h", ["Mod+Shift+H"], false, sel1, |a| flip(a, true);
    "flip-v", "Flip vertically", "flip-v", ["Mod+Shift+J"], false, sel1, |a| flip(a, false);
    "rotate-ccw", "Rotate 90° left", "rotate", ["Comma"], false, sel1, |a| rotate(a, 90.0);
    "rotate-cw", "Rotate 90° right", "", ["Period"], false, sel1, |a| rotate(a, -90.0);
    "union", "Union", "union", ["Alt+Plus"], false, sel2, |a| { a.arrange(|e, r| e.boolean(r, BoolOp::Union)); };
    "subtract", "Subtract", "subtract", ["Alt+Minus"], false, sel2, |a| { a.arrange(|e, r| e.boolean(r, BoolOp::Subtract)); };
    "intersect", "Intersection", "intersect", ["Alt+8"], false, sel2, |a| { a.arrange(|e, r| e.boolean(r, BoolOp::Intersect)); };
    "weld", "Weld all", "", ["Mod+W"], false, sel1, |a| { a.arrange(|e, r| e.weld(r)); };
    "cut-shapes", "Cut with the topmost shape", "", ["Alt+Shift+C"], true, sel2, |a| { a.arrange(|e, r| e.cut_with_top(r)); };
    "offset", "Offset…", "offset", ["Alt+O"], false, sel1, |a| a.dialog = Some(dialogs::offset_form());
    "slots", "Resize slots…", "", [], true, sel1, |a| a.dialog = Some(dialogs::slots_form());
    "grid-array", "Grid array…", "array", ["Alt+Shift+A"], false, sel1, |a| a.dialog = Some(dialogs::grid_form());
    "circular-array", "Circular array…", "", [], false, sel1, |a| a.dialog = Some(dialogs::circular_form(a));
    "copy-along", "Copy along path…", "", [], true, sel2, |a| a.dialog = Some(dialogs::along_form());
    "exit-array", "Take shapes out of the array", "", [], true, has_array, |a| { a.apply(|e| e.exit_array()); };
    "flatten-array", "Turn array into separate shapes", "", [], true, has_array, |a| { a.arrange(|e, r| e.flatten_arrays(r)); };
    "nest", "Nest shapes…", "", ["Alt+N"], true, sel1, |a| a.dialog = Some(dialogs::nest_form(a));
    "taper", "Taper warp…", "", [], true, sel1, |a| a.dialog = Some(dialogs::taper_form(a));
    "trace", "Trace image…", "", ["Alt+T"], false, one_image, |a| a.dialog = Some(Dialog::Trace(Default::default()));
    "mask", "Apply mask to image", "", [], true, mask_pair, apply_mask;
    "unmask", "Remove mask and crop", "", [], true, has_mask, remove_mask;
    "flatten-mask", "Flatten mask into the image", "", [], true, has_mask, flatten_mask;
    "refresh-image", "Reload image from disk", "", ["F5"], true, one_image, dialogs::refresh_image;
    "replace-image", "Replace image…", "", [], true, one_image, |a| dialogs::replace_image(a, false);
    "replace-fit", "Replace image and fit to frame…", "", [], true, one_image, |a| dialogs::replace_image(a, true);
    "shape-maker", "Shape maker…", "", [], false, ok, |a| a.dialog = Some(Dialog::ShapeMaker(Default::default()));
    "generators", "Test pattern generator…", "", [], false, ok, |a| a.dialog = Some(Dialog::Generator(Default::default()));
    "copy-settings", "Copy operation settings", "", [], true, has_op, |a| { a.op_clip = a.current_op.and_then(|o| a.editor.project().operation(o)).map(|o| o.layers.clone()); };
    "paste-settings", "Apply copied settings", "", [], true, |a| if a.op_clip.is_none() { Some(tr("why-settings", "Copy operation settings first")) } else { has_op(a) }, |a| if let (Some(l), Some(o)) = (a.op_clip.clone(), a.current_op) { a.edit("Apply settings", |p, _| { let o = p.operation_mut(o)?; o.layers = l; o.preset = None; Ok(()) }); };
    "air-on", "Air assist on for all operations", "", [], true, ok, |a| air(a, true);
    "air-off", "Air assist off for all operations", "", [], true, ok, |a| air(a, false);
    "zoom-page", "Zoom to page", "zoom-page", ["Mod+0"], false, ok, |a| a.frame_page = true;
    "zoom-selection", "Zoom to selection", "zoom-selection", ["Mod+Shift+A"], false, sel1, |a| if let Some(b) = a.scene.bounds(a.editor.selection().iter().copied()) { a.view.frame(b) };
    "zoom-in", "Zoom in", "", ["Mod+Plus"], false, ok, |a| a.view.zoom_at(a.view.rect.center(), 1.25);
    "zoom-out", "Zoom out", "", ["Mod+Minus"], false, ok, |a| a.view.zoom_at(a.view.rect.center(), 0.8);
    "filled", "Filled display", "", ["Alt+Shift+W"], false, ok, |a| a.filled_view = !a.filled_view;
    "travel", "Show travel moves", "", [], true, ok, |a| { a.show_travel = !a.show_travel; if a.show_travel && !a.plan_is_current() { a.request_plan(None) } };
    "preview", "Preview", "preview", ["Alt+P"], false, has_shapes, |a| crate::preview::open(a);
    "layout-reset", "Reset window layout", "", [], false, ok, |a| a.dock = crate::panels::default_layout(a.prefs.general.beginner_mode);
    "side-panels", "Show or hide side panels", "", ["F12"], false, ok, |a| { crate::panels::toggle_side(a); };
    "job-start", "Start job…", "play", ["Alt+S"], false, crate::machine::why_not_start, crate::machine::ask_start;
    "job-pause", "Pause or resume", "pause", ["Pause"], false, crate::machine::why_not_pause, crate::machine::pause_resume;
    "job-stop", "Stop", "stop", ["Mod+Pause"], false, crate::machine::why_not_stop, crate::machine::stop;
    "frame", "Frame job", "frame", [], false, crate::machine::why_not_ready, |a| crate::machine::frame(a, false);
    "frame-hull", "Frame with rubber band", "", [], true, crate::machine::why_not_ready, |a| crate::machine::frame(a, true);
    "home", "Home", "home", [], false, crate::machine::why_not_home, |a| { crate::machine::command(a, taglio_device::session::Command::Home); };
    "devices", "Devices…", "laser", [], false, ok, |a| a.dialog = Some(Dialog::Devices);
    "galvo-field", "Correct the lens field…", "", [], true, crate::galvo::why_not, crate::galvo::open;
    "settings", "Settings…", "settings", ["Mod+Comma"], false, ok, |a| a.dialog = Some(Dialog::Settings(0));
    "notes", "Notes and checklist…", "", ["Mod+Shift+K"], false, ok, |a| a.dialog = Some(Dialog::Notes);
    "help", "User guide", "", ["F1"], false, ok, crate::settings::open_help;
    "support", "Create support archive…", "", [], false, ok, crate::settings::prepare_support;
    "updates", "Check for updates…", "", [], false, ok, |a| a.dialog = Some(Dialog::Settings(6));
    "about", "About Taglio", "", [], false, ok, |a| a.dialog = Some(Dialog::About);
};
pub fn get(id: &str) -> Option<&'static Cmd> {
    ALL.iter().find(|c| c.id == id)
}
/// Commands and tools for the shortcut editor.
pub fn hotkey_commands() -> Vec<taglio_library::hotkeys::Command> {
    let tools = Tool::BAR.iter().map(|t| (t.2, t.3, tool_keys(t.0)));
    ALL.iter()
        .map(|c| (c.id, c.en, c.keys))
        .chain(tools)
        .filter_map(|(id, en, keys)| {
            let keys: Vec<&str> = keys
                .iter()
                .map(|k| match *k {
                    k if k.ends_with("Comma") || k.ends_with("Period") || k.ends_with("Minus") || k.ends_with("Pause") => k,
                    k => k,
                })
                .collect();
            let keys: Vec<String> = keys.iter().map(|k| k.replace("Comma", ",").replace("Period", ".").replace("Minus", "-")).collect();
            let good: Vec<&str> = keys.iter().map(String::as_str).filter(|k| k.parse::<taglio_library::hotkeys::Chord>().is_ok()).collect();
            taglio_library::hotkeys::Command::new(id, &tr(id, en), "", &good).ok()
        })
        .collect()
}
fn tool_keys(t: Tool) -> &'static [&'static str] {
    match t {
        Tool::Select => &["Escape"],
        Tool::Node => &["Mod+Shift+N", "N"],
        Tool::Line => &["Mod+L"],
        Tool::Rect => &["Mod+R"],
        Tool::Ellipse => &["Mod+Shift+E"],
        Tool::Text => &["Mod+T"],
        Tool::Measure => &["Alt+M"],
        _ => &[],
    }
}
pub fn run(a: &mut App, id: &str) {
    if let Some(t) = Tool::BAR.iter().find(|t| t.2 == id) {
        a.tools.reset();
        a.tool = t.0;
        return;
    }
    let Some(c) = get(id) else { return };
    match (c.why)(a) {
        Some(w) => a.toast(Level::Info, format!("{}: {w}", tr(c.id, c.en))),
        None => (c.run)(a),
    }
}
/// Run shortcuts that were pressed this frame. Typing in a field has precedence.
pub fn hotkeys(a: &mut App) {
    if a.panel.capturing() {
        return;
    }
    use taglio_library::hotkeys::{Chord, Key};
    let typing = a.ctx.memory(|m| m.focused()).is_some_and(|f| a.ctx.data(|d| d.get_temp::<egui::text_edit::TextEditState>(f)).is_some())
        || a.ctx.egui_wants_keyboard_input() && a.panel.text_focus;
    let node = a.tool == Tool::Node && !a.tools.nodes.is_empty();
    let hits: Vec<String> = a.ctx.input_mut(|i| {
        let mut out = vec![];
        i.events.retain(|e| {
            let (key, m) = match e {
                egui::Event::Key { key, pressed: true, modifiers, repeat, .. } if !*repeat || modifiers.command => (*key, *modifiers),
                // The backend turns these chords into events of their own.
                egui::Event::Copy => (egui::Key::C, egui::Modifiers::COMMAND),
                egui::Event::Cut => (egui::Key::X, egui::Modifiers::COMMAND),
                egui::Event::Paste(_) => (egui::Key::V, egui::Modifiers::COMMAND),
                _ => return true,
            };
            let Ok(k) = key_name(key).parse::<Key>() else { return true };
            let mut c = Chord::new(k);
            c.ctrl = m.ctrl || (m.command && !cfg!(target_os = "macos"));
            c.meta = m.mac_cmd || (m.command && cfg!(target_os = "macos"));
            (c.alt, c.shift) = (m.alt, m.shift);
            let plain = !c.ctrl && !c.meta && !c.alt;
            let edits_text =
                plain || matches!(key, egui::Key::A | egui::Key::C | egui::Key::V | egui::Key::X | egui::Key::Z | egui::Key::Y);
            if typing && edits_text && !matches!(key, egui::Key::F1 | egui::Key::F5 | egui::Key::F12) {
                return true;
            }
            // The node tool uses plain letters and Delete itself.
            if node && plain && key != egui::Key::Escape {
                return true;
            }
            match a.hotkeys.lookup(&c, "") {
                Some(id) => {
                    out.push(id.to_owned());
                    false
                }
                None => true,
            }
        });
        out
    });
    for h in hits {
        if h == "tool-select" {
            if a.dialog.take_if(|d| d.closes_with_escape()).is_some() {
                continue;
            }
            if a.tool == Tool::Select && !a.tools.busy() {
                a.editor.select(Default::default());
            }
        }
        if a.dialog.is_none() {
            run(a, &h);
        }
    }
}
fn key_name(k: egui::Key) -> &'static str {
    match k {
        egui::Key::ArrowUp => "Up",
        egui::Key::ArrowDown => "Down",
        egui::Key::ArrowLeft => "Left",
        egui::Key::ArrowRight => "Right",
        egui::Key::Plus | egui::Key::Equals => "Plus",
        egui::Key::Minus => "-",
        egui::Key::Comma => ",",
        egui::Key::Period => ".",
        k => k.name(),
    }
}
/// Menu entry with shortcut and, when unavailable, the reason as tooltip.
pub fn item(a: &mut App, ui: &mut Ui, id: &str) {
    let Some(c) = get(id) else { return };
    if c.advanced && a.prefs.general.beginner_mode {
        return;
    }
    let why = (c.why)(a);
    let key = a.hotkeys.chords(id).first().map(|c| c.label(a.hotkeys.platform)).unwrap_or_default();
    let checked = matches!((id, a.filled_view, a.show_travel), ("filled", true, _) | ("travel", _, true));
    let text = if checked { format!("✔ {}", tr(c.id, c.en)) } else { tr(c.id, c.en).into_owned() };
    let r = ui.add_enabled(why.is_none(), egui::Button::new(text).shortcut_text(key));
    let r = if let Some(w) = why { r.on_disabled_hover_text(w) } else { r };
    if r.clicked() {
        ui.close();
        (c.run)(a);
    }
}
pub fn items(a: &mut App, ui: &mut Ui, ids: &[&str]) {
    for id in ids {
        if *id == "-" {
            ui.separator();
        } else {
            item(a, ui, id)
        }
    }
}
pub fn tool_button(a: &mut App, ui: &mut Ui, id: &str) {
    let Some(c) = get(id) else { return };
    let why = (c.why)(a);
    let key = a.hotkeys.chords(id).first().map(|c| format!(" ({})", c.label(a.hotkeys.platform))).unwrap_or_default();
    let label = tr(c.id, c.en);
    let r = crate::icons::button(ui, c.icon, &label, false, why.is_none()).on_hover_text(match &why {
        Some(w) => format!("{label}{key}\n{w}"),
        None => format!("{label}{key}"),
    });
    if r.clicked() {
        run(a, id);
    }
}
pub fn menu_bar(a: &mut App, ui: &mut Ui) {
    let menus: [(&str, &str, &[&str]); 7] = [
        (
            "menu-edit",
            "Edit",
            &[
                "undo",
                "redo",
                "-",
                "cut",
                "copy",
                "paste",
                "paste-in-place",
                "duplicate",
                "delete",
                "-",
                "select-all",
                "select-invert",
                "select-operation",
                "select-open-fills",
                "select-contained",
                "select-smaller",
                "-",
                "to-path",
                "to-bitmap",
                "restore-source",
                "break-apart",
                "explode",
                "-",
                "close-paths",
                "close-tolerance",
                "auto-join",
                "simplify",
                "recover-arcs",
                "duplicates",
                "overlaps",
                "reverse",
                "check-fill",
            ],
        ),
        ("menu-arrange", "Arrange", &["group", "ungroup", "auto-group", "-", "forward", "backward", "front", "back", "-"]),
        (
            "menu-tools",
            "Tools",
            &[
                "trace",
                "mask",
                "unmask",
                "flatten-mask",
                "refresh-image",
                "replace-image",
                "replace-fit",
                "-",
                "shape-maker",
                "generators",
                "nest",
                "-",
                "copy-settings",
                "paste-settings",
                "air-on",
                "air-off",
            ],
        ),
        (
            "menu-laser",
            "Laser",
            &["preview", "-", "job-start", "job-pause", "job-stop", "-", "frame", "frame-hull", "home", "-", "devices", "galvo-field"],
        ),
        (
            "menu-view",
            "View",
            &["zoom-page", "zoom-selection", "zoom-in", "zoom-out", "-", "filled", "travel", "-", "side-panels", "layout-reset"],
        ),
        ("menu-help", "Help", &["help", "notes", "-", "support", "updates", "about"]),
        ("", "", &[]),
    ];
    egui::MenuBar::new().ui(ui, |ui| {
        ui.with_layout(crate::i18n::row(), |ui| {
            ui.menu_button(tr("menu-file", "File"), |ui| {
                items(a, ui, &["new", "new-window", "open"]);
                ui.menu_button(tr("menu-recent", "Open recent"), |ui| {
                    let files: Vec<_> = a.prefs.recent.files().iter().map(|f| f.path.clone()).collect();
                    if files.is_empty() {
                        ui.weak(tr("recent-none", "No recent projects"));
                    }
                    for f in files {
                        let there = f.exists();
                        let r = ui
                            .add_enabled(there, egui::Button::new(f.file_name().unwrap_or_default().to_string_lossy()))
                            .on_hover_text(f.display().to_string());
                        if r.on_disabled_hover_text(tr("recent-missing", "The file is no longer there")).clicked() {
                            ui.close();
                            a.guard(After::Open(f));
                        }
                    }
                    if ui.button(tr("recent-clear", "Clear list")).clicked() {
                        a.prefs.recent.clear();
                    }
                });
                items(
                    a,
                    ui,
                    &[
                        "-",
                        "save",
                        "save-as",
                        "-",
                        "import",
                        "export",
                        "export-image",
                        "export-gcode",
                        "-",
                        "print",
                        "backups",
                        "settings",
                        "-",
                        "quit",
                    ],
                );
            });
            for (key, en, list) in menus.into_iter().filter(|m| !m.0.is_empty()) {
                ui.menu_button(tr(key, en), |ui| {
                    egui::ScrollArea::vertical().max_height(ui.ctx().content_rect().height() - 60.0).show(ui, |ui| {
                        items(a, ui, list);
                        if key == "menu-arrange" {
                            ui.menu_button(tr("menu-align", "Align"), |ui| {
                                items(
                                    a,
                                    ui,
                                    &["align-left", "align-right", "align-top", "align-bottom", "align-h", "align-v", "align-center"],
                                )
                            });
                            ui.menu_button(tr("menu-page", "Move to page"), |ui| {
                                items(
                                    a,
                                    ui,
                                    &[
                                        "page-center",
                                        "page-bl",
                                        "page-br",
                                        "page-tl",
                                        "page-tr",
                                        "-",
                                        "dock-left",
                                        "dock-right",
                                        "dock-up",
                                        "dock-down",
                                    ],
                                )
                            });
                            if !a.prefs.general.beginner_mode {
                                ui.menu_button(tr("menu-distribute", "Distribute"), |ui| {
                                    items(
                                        a,
                                        ui,
                                        &[
                                            "distribute-h",
                                            "distribute-v",
                                            "space-h",
                                            "space-v",
                                            "-",
                                            "same-width",
                                            "same-height",
                                            "-",
                                            "together-h",
                                            "together-v",
                                        ],
                                    )
                                });
                            }
                            items(
                                a,
                                ui,
                                &[
                                    "-",
                                    "flip-h",
                                    "flip-v",
                                    "rotate-ccw",
                                    "rotate-cw",
                                    "-",
                                    "union",
                                    "subtract",
                                    "intersect",
                                    "weld",
                                    "cut-shapes",
                                    "offset",
                                    "slots",
                                    "-",
                                    "grid-array",
                                    "circular-array",
                                    "copy-along",
                                    "exit-array",
                                    "flatten-array",
                                    "-",
                                    "taper",
                                ],
                            );
                        }
                        if key == "menu-tools" {
                            ui.separator();
                            for t in Tool::BAR.iter().skip(1) {
                                if ui.selectable_label(a.tool == t.0, tr(t.2, t.3)).clicked() {
                                    run(a, t.2);
                                    ui.close();
                                }
                            }
                        }
                        if key == "menu-view" {
                            ui.separator();
                            crate::panels::window_menu(a, ui);
                        }
                    });
                });
            }
            crate::update::notice(a, ui);
        });
    });
}
pub fn context_menu(a: &mut App, ui: &mut Ui) {
    items(
        a,
        ui,
        &[
            "cut",
            "copy",
            "paste",
            "duplicate",
            "delete",
            "-",
            "group",
            "ungroup",
            "to-path",
            "-",
            "flip-h",
            "flip-v",
            "-",
            "zoom-selection",
        ],
    );
    let locked = a.editor.selected().iter().any(|s| s.locked);
    if ui
        .add_enabled(
            !a.editor.selection().is_empty(),
            egui::Button::new(if locked { tr("unlock-shapes", "Unlock") } else { tr("lock-shapes", "Lock") }),
        )
        .clicked()
    {
        set_locked(a, !locked);
        ui.close();
    }
    if !a.editor.project().shapes.iter().any(|s| s.locked) {
        return;
    }
    if ui.button(tr("unlock-all", "Unlock everything")).clicked() {
        a.edit("Unlock", |p, _| {
            p.shapes.iter_mut().for_each(|s| {
                if s.locked {
                    Arc::make_mut(s).locked = false
                }
            });
            Ok(())
        });
        ui.close();
    }
}
pub fn set_locked(a: &mut App, on: bool) {
    a.edit("Lock", |p, sel| {
        for s in p.shapes.iter_mut().filter(|s| sel.contains(&s.id)) {
            Arc::make_mut(s).locked = on;
        }
        Ok(())
    });
}
// ----- command bodies
fn new_window(a: &mut App) {
    let r = std::env::current_exe().and_then(|e| std::process::Command::new(e).spawn());
    a.report(r.map_err(|e| format!("{}: {e}", tr("window-failed", "A new window could not be opened"))));
}
fn has_clip(a: &App) -> Why {
    a.clip.is_none().then(|| tr("why-clipboard", "Copy something first"))
}
fn paste(a: &mut App, in_place: bool) {
    let Some(c) = a.clip.clone() else { return };
    let (dx, dy) = if in_place {
        (0.0, 0.0)
    } else if let (Some(m), Some(b)) = (a.cursor, a.with_resolver(|r| r.bounds_all(c.shapes.iter().map(|s| &**s)))) {
        let d = m - b.center();
        (d.x, d.y)
    } else {
        (5.0, -5.0)
    };
    a.apply(|e| e.paste(&c, dx, dy));
}
fn one_image(a: &App) -> Why {
    let s = a.editor.selected();
    if s.len() == 1 && matches!(s[0].kind, ShapeKind::Bitmap(_)) { None } else { Some(tr("why-image", "Select one image")) }
}
fn has_array(a: &App) -> Why {
    if a.editor.selected().iter().any(|s| matches!(s.kind, ShapeKind::Array(_))) { None } else { Some(tr("why-array", "Select an array")) }
}
fn has_backup(a: &App) -> Why {
    if a.editor.selected().iter().any(|s| s.backup.is_some()) {
        None
    } else {
        Some(tr("why-backup", "The selection was not converted from text or a shape"))
    }
}
fn restore_source(a: &mut App) {
    a.edit("Restore source", |p, sel| {
        for id in sel.iter() {
            let s = p.find_mut(*id)?;
            if let Some(b) = s.backup.take() {
                s.kind = *b;
            }
        }
        Ok(())
    });
}
fn check_fill(a: &mut App) {
    let mut out = vec![];
    for s in a.editor.selected() {
        match a.with_resolver(|r| arrange::world_path(r, s)) {
            Ok(p) => out.extend(hygiene::check_fill(&p).err().map(|m| format!("{}: {m}", s.label()))),
            Err(e) => out.push(e.to_string()),
        }
    }
    if out.is_empty() {
        a.info(tr("fill-good", "The selection can be filled."));
    } else {
        a.toast(Level::Warn, out.join("\n"));
    }
}
fn air(a: &mut App, on: bool) {
    a.edit("Air assist", |p, _| {
        p.operations.iter_mut().flat_map(|o| &mut o.layers).for_each(|l| l.air_assist = on);
        Ok(())
    });
}
/// Move the selection in one direction up to the next shape or the page edge.
fn dock(a: &mut App, dx: f64, dy: f64) {
    let ids = a.editor.selection().clone();
    let Some(b) = a.scene.bounds(ids.iter().copied()) else { return };
    let page = a.editor.project().workspace_rect();
    let mut d = if dx > 0.0 {
        page.x1 - b.x1
    } else if dx < 0.0 {
        b.x0 - page.x0
    } else if dy > 0.0 {
        page.y1 - b.y1
    } else {
        b.y0 - page.y0
    };
    for s in a.editor.project().shapes.iter().filter(|s| s.visible && !ids.contains(&s.id)) {
        let Some(o) = a.scene.get(s.id).and_then(|s| s.bounds) else { continue };
        let beside = if dx != 0.0 { o.y0 < b.y1 && o.y1 > b.y0 } else { o.x0 < b.x1 && o.x1 > b.x0 };
        let gap = if dx > 0.0 {
            o.x0 - b.x1
        } else if dx < 0.0 {
            b.x0 - o.x1
        } else if dy > 0.0 {
            o.y0 - b.y1
        } else {
            b.y0 - o.y1
        };
        if beside && gap >= -1e-9 {
            d = d.min(gap);
        }
    }
    a.apply(|e| e.transform_selection(Affine::translate((dx * d, dy * d)), "Push", None));
}
fn mask_pair(a: &App) -> Why {
    let s = a.editor.selected();
    let images = s.iter().filter(|s| matches!(s.kind, ShapeKind::Bitmap(_))).count();
    if s.len() >= 2 && images == 1 && !s.iter().any(|s| matches!(s.kind, ShapeKind::Model(_))) {
        None
    } else {
        Some(tr("why-mask", "Select one image and the closed shapes to use as mask"))
    }
}
fn has_mask(a: &App) -> Why {
    if a.editor.selected().iter().any(|s| matches!(&s.kind, ShapeKind::Bitmap(b) if b.mask.is_some() || b.crop.is_some())) {
        None
    } else {
        Some(tr("why-masked", "Select an image with a mask"))
    }
}
fn apply_mask(a: &mut App) {
    a.arrange(|e, r| {
        let (img, others): (Vec<&Shape>, Vec<&Shape>) = e.selected().into_iter().partition(|s| s.is_raster());
        let image = img.first().ok_or(DocumentError::NothingSelected)?;
        let (id, inv) = (image.id, image.transform.inverse());
        let mut m = taglio_document::geometry::PathData::default();
        for o in &others {
            m.contours.extend(arrange::world_path(r, o)?.transformed(inv).contours);
        }
        if m.contours.iter().any(|c| !c.closed) {
            return Err(DocumentError::Invalid(tr("mask-open", "The mask must consist of closed shapes").into_owned()));
        }
        e.edit("Apply mask", |p, sel| {
            if let ShapeKind::Bitmap(b) = &mut p.find_mut(id)?.kind {
                b.mask = Some(m);
            }
            let gone: Vec<_> = sel.iter().filter(|s| **s != id).copied().collect();
            p.shapes.retain(|s| !gone.contains(&s.id));
            *sel = [id].into();
            Ok(())
        })
    });
}
fn remove_mask(a: &mut App) {
    a.edit("Remove mask", |p, sel| {
        for id in sel.iter() {
            if let ShapeKind::Bitmap(b) = &mut p.find_mut(*id)?.kind {
                (b.mask, b.crop) = (None, None);
            }
        }
        Ok(())
    });
}
fn flatten_mask(a: &mut App) {
    a.edit("Flatten mask", |p, sel| {
        for id in sel.clone() {
            let ShapeKind::Bitmap(b) = &p.find(id).ok_or(DocumentError::NoSuchShape)?.kind else { continue };
            let src = p.resources.get(&b.image).ok_or_else(|| DocumentError::Invalid("the image is missing".into()))?.clone();
            let out = taglio_raster::flatten_mask(&src.bytes, b.width, b.height, b.mask.as_ref(), b.crop.as_ref())
                .map_err(|e| DocumentError::Invalid(e.to_string()))?;
            let new = p.add_resource(Resource::new(format!("{} (masked)", src.name), None, out));
            if let ShapeKind::Bitmap(b) = &mut p.find_mut(id)?.kind {
                (b.image, b.mask, b.crop) = (new, None, None);
            }
        }
        Ok(())
    });
}
/// The next key combination, for the hotkey editor. The inner `None` means Escape.
pub fn captured(ctx: &egui::Context) -> Option<Option<taglio_library::hotkeys::Chord>> {
    use taglio_library::hotkeys::{Chord, Key};
    ctx.input_mut(|i| {
        let mut found = None;
        i.events.retain(|e| {
            let (key, m) = match e {
                egui::Event::Key { key, pressed: true, modifiers, .. } => (*key, *modifiers),
                egui::Event::Copy => (egui::Key::C, egui::Modifiers::COMMAND),
                egui::Event::Cut => (egui::Key::X, egui::Modifiers::COMMAND),
                egui::Event::Paste(_) => (egui::Key::V, egui::Modifiers::COMMAND),
                _ => return true,
            };
            if key == egui::Key::Escape {
                found = Some(None);
            } else if let Ok(k) = key_name(key).parse::<Key>() {
                let mut c = Chord::new(k);
                c.ctrl = m.ctrl || (m.command && !cfg!(target_os = "macos"));
                c.meta = m.mac_cmd || (m.command && cfg!(target_os = "macos"));
                (c.alt, c.shift) = (m.alt, m.shift);
                found = Some(Some(c));
            }
            false
        });
        found
    })
}
