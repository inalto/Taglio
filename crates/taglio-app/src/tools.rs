//! Interactive tools. Each gesture ends in an undoable document command.
use crate::app::App;
use crate::canvas::{self, View};
use crate::i18n::tr;
use crate::theme;
use eframe::egui::{self, Color32, Key, Pos2, Shape as EShape, Stroke, Ui, pos2, vec2};
use std::sync::Arc;
use taglio_document::arrange::world_path;
use taglio_document::geometry::edit;
use taglio_document::geometry::{Affine, Contour, NodeId, PathData, Point, Rect, Segment, Vec2, warp};
use taglio_document::*;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Tool {
    Select,
    Node,
    Rect,
    Ellipse,
    Polygon,
    Line,
    Curve,
    Text,
    Code,
    Measure,
    Tabs,
    StartPoint,
    Trim,
    Extend,
    Fillet,
    Mirror,
    TwoPoint,
    Center,
    Warp,
    Deform,
    LaserPosition,
    Target,
}
impl Tool {
    pub const BAR: [(Tool, &'static str, &'static str, &'static str); 21] = [
        (Tool::Select, "select", "tool-select", "Select and transform"),
        (Tool::Node, "node", "tool-node", "Edit nodes"),
        (Tool::Line, "line", "tool-line", "Draw lines"),
        (Tool::Curve, "curve", "tool-curve", "Draw curves"),
        (Tool::Rect, "rect", "tool-rect", "Rectangle"),
        (Tool::Ellipse, "ellipse", "tool-ellipse", "Ellipse"),
        (Tool::Polygon, "polygon", "tool-polygon", "Polygon"),
        (Tool::Text, "text", "tool-text", "Text"),
        (Tool::Code, "code", "tool-code", "Barcode or QR code"),
        (Tool::Measure, "measure", "tool-measure", "Measure"),
        (Tool::Tabs, "tabs", "tool-tabs", "Place tabs"),
        (Tool::StartPoint, "start", "tool-start", "Set start point and direction"),
        (Tool::Trim, "trim", "tool-trim", "Trim at crossings"),
        (Tool::Extend, "extend", "tool-extend", "Extend to the next path"),
        (Tool::Fillet, "fillet", "tool-fillet", "Round a corner"),
        (Tool::Mirror, "mirror", "tool-mirror", "Mirror across a line"),
        (Tool::TwoPoint, "rotate", "tool-two-point", "Rotate and scale with two points"),
        (Tool::Warp, "polygon", "tool-warp", "Four-corner warp"),
        (Tool::Deform, "array", "tool-deform", "Sixteen-point deform"),
        (Tool::Center, "center", "tool-center", "Find a circle centre"),
        (Tool::LaserPosition, "laser", "tool-laser-position", "Move the laser to a point"),
    ];
    pub fn hint(self) -> std::borrow::Cow<'static, str> {
        match self {
            Tool::Select => tr(
                "hint-select",
                "Click to select, drag to move. Shift adds, Ctrl toggles. Drag to the right for contained, to the left for touched shapes.",
            ),
            Tool::Node => tr(
                "hint-node",
                "Drag nodes and handles. I insert, M midpoint, D delete, S smooth, C corner, L line, U curve, B break, A align.",
            ),
            Tool::Line => {
                tr("hint-line", "Click for points. Enter or double-click ends, click the first point to close, Backspace removes the last.")
            }
            Tool::Curve => tr("hint-curve", "Click for corners, drag for curves. Enter ends, click the first point to close."),
            Tool::Rect | Tool::Ellipse | Tool::Polygon => {
                tr("hint-shape", "Drag to draw. Shift keeps the proportions, Ctrl draws from the centre.")
            }
            Tool::Text => tr("hint-text", "Click where the text should start."),
            Tool::Code => tr("hint-code", "Click where the code should be."),
            Tool::Measure => tr("hint-measure", "Drag between two points, or point at a shape."),
            Tool::Tabs => tr("hint-tabs", "Click a contour to add a tab, click a tab to remove it."),
            Tool::StartPoint => tr("hint-start", "Click a node to start there. Shift-click reverses, Alt-click resets."),
            Tool::Trim => tr("hint-trim", "Click the part of a line to remove."),
            Tool::Extend => tr("hint-extend", "Click near the end of an open line."),
            Tool::Fillet => tr("hint-fillet", "Click a corner. The radius is in the tool options."),
            Tool::Mirror => tr("hint-mirror", "Select shapes, then drag the mirror line."),
            Tool::TwoPoint => tr("hint-two-point", "Click a fixed point, then drag a second point to its new place. Shift only rotates."),
            Tool::Center => tr("hint-center", "Click three points on the edge of a circle."),
            Tool::Warp | Tool::Deform => tr("hint-warp", "Drag the control points. Enter applies, Escape cancels."),
            Tool::LaserPosition => tr("hint-laser", "Click to move the laser there with the beam off."),
            Tool::Target => tr("hint-target", "Click the target mark in the design."),
        }
    }
}
#[derive(Debug, Clone, Copy, PartialEq)]
enum Handle {
    Scale(i8, i8),
    Rotate,
    Shear(bool),
}
#[derive(Debug, Clone, Default)]
enum Drag {
    #[default]
    None,
    Marquee(Pos2),
    Move {
        from: Point,
        bounds: Rect,
        base: Affine,
    },
    Transform {
        h: Handle,
        from: Point,
        bounds: Rect,
        done: Affine,
    },
    Draw(Point),
    Node {
        shape: ShapeId,
        contour: usize,
        node: NodeId,
        last: Point,
    },
    HandleOf {
        shape: ShapeId,
        contour: usize,
        node: NodeId,
        out: bool,
    },
    NodeMarquee(Pos2),
    Control(usize),
    Guide(bool),
    MoveGuide(usize),
    TwoPoint {
        a: Point,
        from: Point,
        done: Affine,
    },
}
pub struct ToolState {
    drag: Drag,
    serial: u64,
    pub points: Vec<Point>,
    pub curve: Contour,
    pub nodes: Vec<(ShapeId, usize, NodeId)>,
    pub grid: Vec<Point>,
    pub warp_bounds: Rect,
    pub measured: Option<(Point, Point)>,
    pub sides: f64,
    pub corner_radius: f64,
    pub fillet_radius: f64,
    pub target_index: usize,
}
impl Default for ToolState {
    fn default() -> Self {
        Self {
            drag: Drag::None,
            serial: 0,
            points: vec![],
            curve: Default::default(),
            nodes: vec![],
            grid: vec![],
            warp_bounds: Rect::ZERO,
            measured: None,
            sides: 6.0,
            corner_radius: 0.0,
            fillet_radius: 3.0,
            target_index: 0,
        }
    }
}
impl ToolState {
    pub fn reset(&mut self) {
        self.drag = Drag::None;
        self.points.clear();
        self.curve = Default::default();
        self.nodes.clear();
        self.grid.clear();
        self.measured = None;
    }
    pub fn busy(&self) -> bool {
        !matches!(self.drag, Drag::None)
    }
}
const HIT: f32 = 7.0;

pub fn run(app: &mut App, ui: &mut Ui, r: &egui::Response, p: &egui::Painter) {
    let panning = ui.input(|i| i.key_down(Key::Space));
    let raw = r.hover_pos().or(r.interact_pointer_pos());
    let world = raw.map(|q| app.view.to_world(q));
    let snapped = world.map(|w| snap(app, w, ui.input(|i| i.modifiers.alt)));
    app.cursor = snapped;
    if r.hovered() {
        ui.set_cursor_icon(canvas::cursor_for(&app.tool));
    }
    if panning {
        return;
    }
    if r.clicked() || r.drag_started() {
        r.request_focus();
    }
    // Guides can be pulled out of the rulers with every tool.
    if r.drag_started_by(egui::PointerButton::Primary)
        && let Some(v) = ui.input(|i| i.pointer.press_origin()).and_then(|q| canvas::on_ruler(&app.view, q))
    {
        app.tools.drag = Drag::Guide(v);
    }
    if let Drag::Guide(v) = app.tools.drag {
        if let Some(w) = snapped {
            let q = app.view.to_screen(w);
            let l = if v {
                [pos2(q.x, app.view.rect.top()), pos2(q.x, app.view.rect.bottom())]
            } else {
                [pos2(app.view.rect.left(), q.y), pos2(app.view.rect.right(), q.y)]
            };
            p.line_segment(l, Stroke::new(1.0, theme::canvas(false).guide));
            if r.drag_stopped() {
                app.tools.drag = Drag::None;
                if raw.is_some_and(|q| canvas::on_ruler(&app.view, q).is_none()) {
                    app.edit("Add guide", |p, _| {
                        p.guides.push(Guide { vertical: v, pos: if v { w.x } else { w.y } });
                        Ok(())
                    });
                }
            }
        }
        return;
    }
    let (Some(raw), Some(world), Some(at)) = (raw, world, snapped) else {
        decorate(app, p, None);
        return;
    };
    let keys = ui.input(|i| i.modifiers);
    match app.tool {
        Tool::Select => select(app, ui, r, p, raw, world),
        Tool::Node => node(app, ui, r, p, raw, at),
        Tool::Rect | Tool::Ellipse | Tool::Polygon => shape(app, r, p, at, keys),
        Tool::Line => line(app, ui, r, p, raw, at),
        Tool::Curve => curve(app, ui, r, p, raw, at),
        Tool::Text => {
            if r.clicked() {
                let t = app.text_defaults.clone();
                app.add_shape(Shape::new(ShapeKind::Text(t), None).at(at.x, at.y));
                app.tool = Tool::Select;
                app.focus_text = true;
            }
        }
        Tool::Code => {
            if r.clicked() {
                app.add_shape(Shape::new(ShapeKind::Barcode(BarcodeShape::default()), None).at(at.x, at.y));
                app.tool = Tool::Select;
            }
        }
        Tool::Measure => measure(app, r, p, world, at),
        Tool::Tabs => tabs(app, r, p, world),
        Tool::StartPoint => start(app, r, p, raw, keys),
        Tool::Trim | Tool::Extend => trim(app, r, world),
        Tool::Fillet => fillet(app, r, raw),
        Tool::Mirror => mirror(app, r, p, at),
        Tool::TwoPoint => two_point(app, r, p, at, keys.shift),
        Tool::Center => center(app, r, p, at),
        Tool::Warp | Tool::Deform => warp_tool(app, ui, r, p, raw, at),
        Tool::LaserPosition => {
            p.circle_stroke(raw, 6.0, Stroke::new(1.5, theme::DANGER));
            if r.clicked() {
                app.laser_to_design_point(at);
            }
        }
        Tool::Target => {
            if r.clicked() {
                let i = app.tools.target_index.min(1);
                app.edit("Set design target", |p, _| {
                    p.print_and_cut.design_targets[i] = Some(at);
                    Ok(())
                });
                app.tool = Tool::Select;
            }
        }
    }
    decorate(app, p, Some(at));
}
pub fn snap(app: &App, w: Point, off: bool) -> Point {
    let g = &app.editor.project().grid;
    if off {
        return w;
    }
    let tol = 8.0 / app.view.scale;
    let skip = if app.tools.busy() { app.editor.selection().clone() } else { Selection::new() };
    if g.snap_objects
        && let Some(q) = app.scene.snap(w, tol, &skip)
    {
        return q;
    }
    let mut q = w;
    let (mut gx, mut gy) = (false, false);
    if g.snap_guides {
        for u in &app.editor.project().guides {
            if u.vertical && (u.pos - w.x).abs() <= tol {
                q.x = u.pos;
                gx = true;
            } else if !u.vertical && (u.pos - w.y).abs() <= tol {
                q.y = u.pos;
                gy = true;
            }
        }
    }
    if g.snap_grid {
        let s = canvas::grid_step(g.spacing, app.view.scale);
        let near = |v: f64| (v / s).round() * s;
        if !gx && (near(w.x) - w.x).abs() <= tol {
            q.x = near(w.x);
        }
        if !gy && (near(w.y) - w.y).abs() <= tol {
            q.y = near(w.y);
        }
    }
    q
}
fn handles(v: &View, b: Rect) -> Vec<(Handle, Pos2)> {
    let r = v.rect_to_screen(b).expand(6.0);
    let c = r.center();
    let mut o = vec![];
    for (x, px) in [(-1i8, r.left()), (0, c.x), (1, r.right())] {
        for (y, py) in [(-1i8, r.bottom()), (0, c.y), (1, r.top())] {
            if (x, y) != (0, 0) {
                o.push((Handle::Scale(x, y), pos2(px, py)));
            }
        }
    }
    o.push((Handle::Rotate, pos2(c.x, r.top() - 22.0)));
    o.push((Handle::Shear(true), pos2(r.right() + 16.0, r.bottom())));
    o.push((Handle::Shear(false), pos2(r.left(), r.top() - 16.0)));
    o
}
fn decorate(app: &App, p: &egui::Painter, _at: Option<Point>) {
    if app.tool != Tool::Select && app.tool != Tool::TwoPoint && app.tool != Tool::Mirror {
        return;
    }
    let Some(b) = app.scene.bounds(app.editor.selection().iter().copied()) else { return };
    let r = app.view.rect_to_screen(b).expand(6.0);
    p.extend(EShape::dashed_line(
        &[r.left_top(), r.right_top(), r.right_bottom(), r.left_bottom(), r.left_top()],
        Stroke::new(1.0, theme::EMBER),
        5.0,
        3.0,
    ));
    if app.tool == Tool::Select && !matches!(app.tools.drag, Drag::Move { .. }) {
        for (h, q) in handles(&app.view, b) {
            match h {
                Handle::Scale(..) => p.rect(
                    egui::Rect::from_center_size(q, vec2(8.0, 8.0)),
                    1.5,
                    Color32::WHITE,
                    Stroke::new(1.5, theme::EMBER),
                    egui::StrokeKind::Middle,
                ),
                Handle::Rotate => p.circle(q, 5.0, Color32::WHITE, Stroke::new(1.5, theme::EMBER)),
                Handle::Shear(_) => {
                    let d = [q + vec2(-5.0, 4.0), q + vec2(-1.0, -4.0), q + vec2(5.0, -4.0), q + vec2(1.0, 4.0)];
                    p.add(EShape::convex_polygon(d.to_vec(), Color32::WHITE, Stroke::new(1.2, theme::EMBER)))
                }
            };
        }
        let u = app.editor.project().units;
        p.text(
            r.center_bottom() + vec2(0.0, 8.0),
            egui::Align2::CENTER_TOP,
            format!("{:.2} × {:.2} {}", u.from_mm(b.width()), u.from_mm(b.height()), u.suffix()),
            egui::FontId::proportional(11.0),
            theme::EMBER,
        );
    }
}
fn select(app: &mut App, ui: &mut Ui, r: &egui::Response, p: &egui::Painter, raw: Pos2, world: Point) {
    let keys = ui.input(|i| i.modifiers);
    let bounds = app.scene.bounds(app.editor.selection().iter().copied());
    let tol = HIT as f64 / app.view.scale;
    let proj = app.editor.project().clone();
    let filled = app.filled_view;
    let fills = |o: Option<OperationId>| filled || o.and_then(|o| proj.operation(o)).is_some_and(Operation::fills);
    let over =
        |q: Pos2, b: Option<Rect>, v: &View| b.and_then(|b| handles(v, b).into_iter().find(|h| h.1.distance(q) <= HIT + 1.0)).map(|h| h.0);
    if let Some(h) = over(raw, bounds, &app.view) {
        ui.set_cursor_icon(match h {
            Handle::Scale(x, y) if x == 0 || y == 0 => {
                if x == 0 {
                    egui::CursorIcon::ResizeVertical
                } else {
                    egui::CursorIcon::ResizeHorizontal
                }
            }
            Handle::Scale(x, y) => {
                if x == y {
                    egui::CursorIcon::ResizeNeSw
                } else {
                    egui::CursorIcon::ResizeNwSe
                }
            }
            Handle::Rotate => egui::CursorIcon::Alias,
            Handle::Shear(h) => {
                if h {
                    egui::CursorIcon::ResizeHorizontal
                } else {
                    egui::CursorIcon::ResizeVertical
                }
            }
        });
    }
    if r.drag_started_by(egui::PointerButton::Primary) {
        let origin = ui.input(|i| i.pointer.press_origin()).unwrap_or(raw);
        let from = app.view.to_world(origin);
        app.tools.serial += 1;
        app.tools.drag = if let (Some(h), Some(b)) = (over(origin, bounds, &app.view), bounds) {
            Drag::Transform { h, from, bounds: b, done: Affine::IDENTITY }
        } else if let Some(id) = app.scene.hit(&proj, from, tol, fills) {
            if !app.editor.selection().contains(&id) {
                let mut s = if keys.shift { app.editor.selection().clone() } else { Selection::new() };
                s.insert(id);
                app.editor.select(s);
            }
            if keys.ctrl || keys.alt {
                let _ = app.editor.duplicate();
                app.refresh_scene();
            }
            Drag::Move {
                from,
                bounds: app.scene.bounds(app.editor.selection().iter().copied()).unwrap_or(Rect::ZERO),
                base: Affine::IDENTITY,
            }
        } else if let Some(i) = proj.guides.iter().position(|g| (if g.vertical { from.x } else { from.y } - g.pos).abs() <= tol) {
            Drag::MoveGuide(i)
        } else {
            Drag::Marquee(origin)
        };
    }
    let key = format!("drag{}", app.tools.serial);
    match app.tools.drag.clone() {
        Drag::Marquee(o) => {
            let rect = egui::Rect::from_two_pos(o, raw);
            let crossing = raw.x < o.x;
            let c = if crossing { theme::SAFE } else { theme::EMBER };
            p.rect(rect, 0.0, c.gamma_multiply(0.12), Stroke::new(1.0, c), egui::StrokeKind::Middle);
            if r.drag_stopped() {
                let w = Rect::from_points(app.view.to_world(rect.left_bottom()), app.view.to_world(rect.right_top()));
                let hit = app.scene.in_rect(&proj, w, crossing);
                let mut s = if keys.shift || keys.command { app.editor.selection().clone() } else { Selection::new() };
                for h in hit {
                    if keys.command && s.contains(&h) {
                        s.remove(&h);
                    } else {
                        s.insert(h);
                    }
                }
                app.editor.select(s);
            }
        }
        Drag::Move { from, bounds, base } => {
            let mut d = world - from;
            if keys.shift {
                if d.x.abs() > d.y.abs() { d.y = 0.0 } else { d.x = 0.0 }
            }
            // Snap whichever corner or centre of the selection comes closest.
            if !keys.alt {
                let moved = bounds + d;
                let mut best: Option<Vec2> = None;
                for a in [
                    moved.center(),
                    Point::new(moved.x0, moved.y0),
                    Point::new(moved.x1, moved.y1),
                    Point::new(moved.x0, moved.y1),
                    Point::new(moved.x1, moved.y0),
                ] {
                    let s = snap(app, a, false) - a;
                    if s.hypot() > 1e-9 && best.is_none_or(|b| s.hypot() < b.hypot()) {
                        best = Some(s);
                    }
                }
                let s = best.unwrap_or(Vec2::ZERO);
                if !keys.shift || d.y == 0.0 {
                    d.x += s.x
                }
                if !keys.shift || d.x == 0.0 {
                    d.y += s.y
                }
            }
            let to = Affine::translate(d);
            app.apply(|e| e.transform_selection(to * base.inverse(), "Move", Some(&key)));
            app.tools.drag = Drag::Move { from, bounds, base: to };
        }
        Drag::Transform { h, from, bounds, done } => {
            let to = handle_transform(h, from, if keys.alt { world } else { snap(app, world, false) }, bounds, keys);
            if to.determinant().abs() > 1e-9 {
                app.apply(|e| e.transform_selection(to * done.inverse(), "Transform", Some(&key)));
                app.tools.drag = Drag::Transform { h, from, bounds, done: to };
            }
        }
        Drag::MoveGuide(i) => {
            let v = proj.guides.get(i).is_some_and(|g| g.vertical);
            let gone = canvas::on_ruler(&app.view, raw).is_some();
            let stop = r.drag_stopped();
            app.edit_key("Move guide", &key, |p, _| {
                if gone && stop {
                    p.guides.remove(i);
                } else if let Some(g) = p.guides.get_mut(i) {
                    g.pos = if v { world.x } else { world.y }
                }
                Ok(())
            });
        }
        _ => {}
    }
    if r.drag_stopped() {
        app.tools.drag = Drag::None;
        app.editor.commit();
    }
    if r.double_clicked() {
        if let Some(id) = app.scene.hit(&proj, world, tol, fills) {
            app.editor.select([id].into());
            match proj.find(id).map(|s| &s.kind) {
                Some(ShapeKind::Path { .. }) => app.tool = Tool::Node,
                Some(ShapeKind::Text(_)) => app.focus_text = true,
                _ => {}
            }
        }
    } else if r.clicked() {
        let mut s = if keys.shift || keys.command { app.editor.selection().clone() } else { Selection::new() };
        if let Some(id) = app.scene.hit(&proj, world, tol, fills) {
            if keys.command && s.contains(&id) {
                s.remove(&id);
            } else {
                s.insert(id);
            }
        }
        app.editor.select(s);
    }
    if r.secondary_clicked()
        && let Some(id) = app.scene.hit(&proj, world, tol, fills)
        && !app.editor.selection().contains(&id)
    {
        app.editor.select([id].into());
    }
    r.context_menu(|ui| crate::commands::context_menu(app, ui));
    // Arrow keys nudge; Shift is coarse, Ctrl fine.
    if r.has_focus() && !app.editor.selection().is_empty() {
        let d = ui.input_mut(|i| {
            let step = if i.modifiers.shift {
                10.0
            } else if i.modifiers.command {
                0.1
            } else {
                1.0
            };
            let mut n = |k| if i.consume_key(i.modifiers, k) { step } else { 0.0 };
            Vec2::new(n(Key::ArrowRight) - n(Key::ArrowLeft), n(Key::ArrowUp) - n(Key::ArrowDown))
        });
        if d != Vec2::ZERO {
            app.apply(|e| e.transform_selection(Affine::translate(d), "Nudge", Some("nudge")));
        }
    }
}
fn handle_transform(h: Handle, from: Point, to: Point, b: Rect, keys: egui::Modifiers) -> Affine {
    let c = b.center();
    match h {
        Handle::Scale(x, y) => {
            let anchor = if keys.command { c } else { Point::new(if x > 0 { b.x0 } else { b.x1 }, if y > 0 { b.y0 } else { b.y1 }) };
            let f = |o: f64, n: f64, a: f64, size: f64| {
                if size < 1e-6 {
                    1.0
                } else {
                    let s = (n - a) / (o - a);
                    if s.is_finite() && s.abs() > 1e-4 { s } else { 1e-4 }
                }
            };
            let corner = Point::new(if x > 0 { b.x1 } else { b.x0 }, if y > 0 { b.y1 } else { b.y0 });
            let d = to - from;
            let mut sx = if x == 0 { 1.0 } else { f(corner.x, corner.x + d.x, anchor.x, b.width()) };
            let mut sy = if y == 0 { 1.0 } else { f(corner.y, corner.y + d.y, anchor.y, b.height()) };
            // Corners keep the proportions unless Shift is held; sides are free unless Shift is held.
            if (x != 0 && y != 0) != keys.shift {
                let s = if y == 0 || (x != 0 && (sx - 1.0).abs() > (sy - 1.0).abs()) { sx } else { sy };
                (sx, sy) = (s, s);
            }
            Affine::translate(anchor.to_vec2()) * Affine::scale_non_uniform(sx, sy) * Affine::translate(-anchor.to_vec2())
        }
        Handle::Rotate => {
            let mut a = (to - c).atan2() - (from - c).atan2();
            if keys.shift || keys.command {
                let s = 15f64.to_radians();
                a = (a / s).round() * s;
            }
            Affine::rotate_about(a, c)
        }
        Handle::Shear(horizontal) => {
            let d = to - from;
            let k = if horizontal { -d.x / b.height().max(1e-6) * 2.0 } else { -d.y / b.width().max(1e-6) * 2.0 };
            let m = if horizontal { Affine::new([1., 0., k, 1., 0., 0.]) } else { Affine::new([1., k, 0., 1., 0., 0.]) };
            Affine::translate(c.to_vec2()) * m * Affine::translate(-c.to_vec2())
        }
    }
}
fn shape(app: &mut App, r: &egui::Response, p: &egui::Painter, at: Point, keys: egui::Modifiers) {
    if r.drag_started_by(egui::PointerButton::Primary) {
        app.tools.drag = Drag::Draw(at);
    }
    let Drag::Draw(from) = app.tools.drag else { return };
    let mut d = at - from;
    if keys.shift {
        let m = d.x.abs().max(d.y.abs());
        d = Vec2::new(m * d.x.signum(), m * d.y.signum());
    }
    let b = if keys.command { Rect::from_points(from - d, from + d) } else { Rect::from_points(from, from + d) };
    let kind = match app.tool {
        Tool::Rect => {
            ShapeKind::Rect { width: b.width(), height: b.height(), radius: app.tools.corner_radius.min(b.width().min(b.height()) / 2.0) }
        }
        Tool::Ellipse => ShapeKind::Ellipse { rx: b.width() / 2.0, ry: b.height() / 2.0 },
        _ => ShapeKind::Polygon { radius: b.width().min(b.height()) / 2.0, sides: app.tools.sides.round() as u32 },
    };
    let s = Shape::new(kind, None).at(b.center().x, b.center().y);
    if let Ok(o) = app.with_resolver(|r| r.outline(&s, &r.vars)) {
        for l in o.transformed(s.transform).flatten(0.1) {
            p.add(EShape::closed_line(l.pts.iter().map(|q| app.view.to_screen(*q)).collect(), Stroke::new(1.5, theme::EMBER)));
        }
    }
    size_label(app, p, b);
    if r.drag_stopped() {
        app.tools.drag = Drag::None;
        if b.width() > 0.05 && b.height() > 0.05 {
            app.add_shape(s);
        }
    }
}
fn size_label(app: &App, p: &egui::Painter, b: Rect) {
    let u = app.editor.project().units;
    let r = app.view.rect_to_screen(b);
    p.text(
        r.center_bottom() + vec2(0.0, 6.0),
        egui::Align2::CENTER_TOP,
        format!("{:.2} × {:.2} {}", u.from_mm(b.width()), u.from_mm(b.height()), u.suffix()),
        egui::FontId::proportional(12.0),
        theme::EMBER,
    );
}
fn line(app: &mut App, ui: &Ui, r: &egui::Response, p: &egui::Painter, raw: Pos2, mut at: Point) {
    if ui.input(|i| i.modifiers.shift)
        && let Some(l) = app.tools.points.last()
    {
        let d = at - *l;
        let a = (d.atan2() / 15f64.to_radians()).round() * 15f64.to_radians();
        at = *l + Vec2::from_angle(a) * d.hypot();
    }
    let v = app.view;
    let mut pts: Vec<Pos2> = app.tools.points.iter().map(|q| v.to_screen(*q)).collect();
    pts.push(v.to_screen(at));
    if pts.len() > 1 {
        let u = app.editor.project().units;
        let len = app.tools.points[app.tools.points.len() - 1].distance(at);
        p.text(
            raw + vec2(14.0, 10.0),
            egui::Align2::LEFT_TOP,
            format!("{:.2} {}", u.from_mm(len), u.suffix()),
            egui::FontId::proportional(11.0),
            theme::EMBER,
        );
        p.add(EShape::line(pts.clone(), Stroke::new(1.5, theme::EMBER)));
    }
    if ui.input(|i| i.key_pressed(Key::Backspace)) {
        app.tools.points.pop();
    }
    let finish = ui.input(|i| i.key_pressed(Key::Enter)) || r.double_clicked() || r.secondary_clicked();
    let close = app.tools.points.len() > 2 && pts[0].distance(raw) < HIT + 2.0;
    if close {
        p.circle_stroke(pts[0], 7.0, Stroke::new(2.0, theme::SAFE));
    }
    if finish || (r.clicked() && close) {
        let pts = std::mem::take(&mut app.tools.points);
        if pts.len() > 1 {
            app.add_shape(Shape::path(PathData { contours: vec![Contour::from_points(pts, close && !finish)] }, None));
        }
    } else if r.clicked() || r.drag_started_by(egui::PointerButton::Primary) || r.drag_stopped() {
        app.tools.points.push(at);
    }
}
fn curve(app: &mut App, ui: &Ui, r: &egui::Response, p: &egui::Painter, raw: Pos2, at: Point) {
    let v = app.view;
    let finish = ui.input(|i| i.key_pressed(Key::Enter)) || r.double_clicked() || r.secondary_clicked();
    let first = app.tools.curve.start().map(|q| v.to_screen(q));
    let close = app.tools.curve.nodes.len() > 1 && first.is_some_and(|f| f.distance(raw) < HIT + 2.0);
    // The handle of the last node lives in `points[0]` until the next node is placed.
    let add = |app: &mut App, at: Point| {
        let h = app.tools.points.first().copied();
        if let (Some(h), Some(l)) = (h, app.tools.curve.nodes.last_mut()) {
            l.seg = Segment::Cubic { c1: h, c2: at };
        }
        app.tools.curve.push(at, Segment::Line);
        app.tools.points.clear();
    };
    if finish || (r.clicked() && close) {
        let mut c = std::mem::take(&mut app.tools.curve);
        if close && !finish {
            c.closed = true;
            if let (Some(h), Some(s), Some(l)) = (app.tools.points.first().copied(), c.start(), c.nodes.last_mut()) {
                l.seg = Segment::Cubic { c1: h, c2: s };
            }
        }
        app.tools.points.clear();
        if c.nodes.len() > 1 {
            app.add_shape(Shape::path(PathData { contours: vec![c] }, None));
        }
        return;
    }
    if r.drag_started_by(egui::PointerButton::Primary) {
        add(app, at);
        app.tools.drag = Drag::Draw(at);
    } else if r.clicked() {
        add(app, at);
    }
    if let Drag::Draw(from) = app.tools.drag {
        app.tools.points = vec![at];
        let n = app.tools.curve.nodes.len();
        if at.distance(from) > 1e-6 {
            app.tools.curve.nodes[n - 1].smooth = true;
            if n > 1 {
                let prev = app.tools.curve.nodes[n - 2];
                let c1 = if let Segment::Cubic { c1, .. } = prev.seg { c1 } else { prev.p.lerp(from, 1.0 / 3.0) };
                app.tools.curve.nodes[n - 2].seg = Segment::Cubic { c1, c2: from - (at - from) };
            }
        }
        p.line_segment([v.to_screen(from - (at - from)), v.to_screen(at)], Stroke::new(1.0, theme::canvas(false).guide));
        if r.drag_stopped() {
            app.tools.drag = Drag::None;
        }
    }
    let mut c = app.tools.curve.clone();
    if !app.tools.busy() && !c.nodes.is_empty() {
        if let (Some(h), Some(l)) = (app.tools.points.first(), c.nodes.last_mut()) {
            l.seg = Segment::Cubic { c1: *h, c2: at };
        }
        c.push(at, Segment::Line);
    }
    if c.nodes.len() > 1 {
        p.add(EShape::line(c.flatten(0.1).pts.iter().map(|q| v.to_screen(*q)).collect(), Stroke::new(1.5, theme::EMBER)));
    }
    for n in &app.tools.curve.nodes {
        p.circle(v.to_screen(n.p), 3.5, Color32::WHITE, Stroke::new(1.5, theme::EMBER));
    }
}
/// Selected top-level paths with their transform, for node level tools.
fn paths(app: &App) -> Vec<(ShapeId, Affine, Arc<PathData>)> {
    app.editor
        .selected()
        .into_iter()
        .filter(|s| !s.locked)
        .filter_map(|s| if let ShapeKind::Path { path } = &s.kind { Some((s.id, s.transform, path.clone())) } else { None })
        .collect()
}
pub fn edit_contours(
    app: &mut App,
    label: &str,
    key: Option<&str>,
    id: ShapeId,
    f: impl FnOnce(&mut PathData) -> taglio_document::Result<()>,
) -> bool {
    let r = app.editor.edit_with(label, key, |p, _| {
        let s = p.find_mut(id)?;
        if let ShapeKind::Path { path } = &mut s.kind {
            f(Arc::make_mut(path))?;
        }
        Ok(())
    });
    app.report(r).is_some()
}
fn node(app: &mut App, ui: &mut Ui, r: &egui::Response, p: &egui::Painter, raw: Pos2, at: Point) {
    let v = app.view;
    let list = paths(app);
    if list.is_empty() && r.clicked() {
        let proj = app.editor.project().clone();
        let hit = app.scene.hit(&proj, v.to_world(raw), HIT as f64 / v.scale, |_| false);
        app.editor.select(hit.into_iter().collect());
        if let Some(s) = hit.and_then(|h| proj.find(h))
            && !matches!(s.kind, ShapeKind::Path { .. })
        {
            app.info(tr("node-convert-first", "Only paths have nodes. Use Edit > Convert to path first."));
        }
        return;
    }
    let mut over_node = None;
    let mut over_handle = None;
    for (id, m, path) in &list {
        for (ci, c) in path.contours.iter().enumerate() {
            for (i, n) in c.nodes.iter().enumerate() {
                let q = v.to_screen(*m * n.p);
                let sel = app.tools.nodes.contains(&(*id, ci, n.id));
                let col = if sel { theme::EMBER } else { Color32::WHITE };
                let near_sel = sel || app.tools.nodes.is_empty() && c.nodes.len() < 60;
                if near_sel {
                    let prev = if i > 0 {
                        Some(i - 1)
                    } else if c.closed {
                        Some(c.nodes.len() - 1)
                    } else {
                        None
                    };
                    let mut hs = vec![];
                    if let Segment::Cubic { c1, .. } = n.seg
                        && (c.closed || i + 1 < c.nodes.len())
                    {
                        hs.push((c1, true));
                    }
                    if let Some(Segment::Cubic { c2, .. }) = prev.map(|k| c.nodes[k].seg) {
                        hs.push((c2, false));
                    }
                    for (h, out) in hs {
                        let hq = v.to_screen(*m * h);
                        p.line_segment([q, hq], Stroke::new(1.0, theme::canvas(false).guide));
                        p.circle(hq, 3.0, theme::canvas(false).guide, Stroke::NONE);
                        if hq.distance(raw) <= HIT && hq.distance(q) > 2.0 {
                            over_handle = Some((*id, ci, n.id, out));
                        }
                    }
                }
                if n.smooth {
                    p.circle(q, 4.0, col, Stroke::new(1.5, theme::EMBER));
                } else {
                    p.rect(
                        egui::Rect::from_center_size(q, vec2(7.0, 7.0)),
                        0.0,
                        col,
                        Stroke::new(1.5, theme::EMBER),
                        egui::StrokeKind::Middle,
                    );
                }
                if i == 0 {
                    p.circle_stroke(q, 7.0, Stroke::new(1.0, theme::SAFE));
                }
                if q.distance(raw) <= HIT {
                    over_node = Some((*id, ci, n.id));
                }
            }
        }
    }
    let world = v.to_world(raw);
    let nearest = list
        .iter()
        .filter_map(|(id, m, path)| {
            let q = path.nearest(m.inverse() * world)?;
            Some((*id, q.0, q.1, q.2, (*m * q.3).distance(world)))
        })
        .min_by(|a, b| a.4.total_cmp(&b.4))
        .filter(|n| n.4 * v.scale <= HIT as f64 * 1.5);
    if r.drag_started_by(egui::PointerButton::Primary) {
        app.tools.serial += 1;
        app.tools.drag = if let Some((shape, contour, node)) = over_node {
            if !app.tools.nodes.contains(&(shape, contour, node)) {
                app.tools.nodes = vec![(shape, contour, node)];
            }
            Drag::Node { shape, contour, node, last: at }
        } else if let Some((shape, contour, node, out)) = over_handle {
            Drag::HandleOf { shape, contour, node, out }
        } else {
            Drag::NodeMarquee(raw)
        };
    }
    let key = format!("node{}", app.tools.serial);
    let inv = |id: ShapeId| list.iter().find(|l| l.0 == id).map(|l| l.1.inverse());
    match app.tools.drag.clone() {
        Drag::Node { shape, contour, node, last } => {
            let sel = app.tools.nodes.clone();
            for (id, _, _) in &list {
                let Some(i) = inv(*id) else { continue };
                let d = (i * at) - (i * last);
                let mine: Vec<_> = sel.iter().filter(|s| s.0 == *id).copied().collect();
                if d.hypot() > 0.0 && !mine.is_empty() {
                    edit_contours(app, "Move nodes", Some(&key), *id, |p| {
                        for (_, c, n) in mine {
                            let c = p.contours.get_mut(c).ok_or(DocumentError::NoSuchShape)?;
                            let q = c.nodes[c.index_of(n)?].p;
                            edit::move_node(c, n, q + d)?;
                        }
                        Ok(())
                    });
                }
            }
            app.tools.drag = Drag::Node { shape, contour, node, last: at };
        }
        Drag::HandleOf { shape, contour, node, out } => {
            if let Some(i) = inv(shape) {
                edit_contours(app, "Move handle", Some(&key), shape, |p| {
                    Ok(edit::move_handle(p.contours.get_mut(contour).ok_or(DocumentError::NoSuchShape)?, node, out, i * world)?)
                });
            }
        }
        Drag::NodeMarquee(o) => {
            let rect = egui::Rect::from_two_pos(o, raw);
            p.rect(rect, 0.0, theme::EMBER.gamma_multiply(0.1), Stroke::new(1.0, theme::EMBER), egui::StrokeKind::Middle);
            if r.drag_stopped() {
                app.tools.nodes = list
                    .iter()
                    .flat_map(|(id, m, path)| {
                        path.contours.iter().enumerate().flat_map(move |(ci, c)| c.nodes.iter().map(move |n| ((*id, ci, n.id), *m * n.p)))
                    })
                    .filter(|x| rect.contains(v.to_screen(x.1)))
                    .map(|x| x.0)
                    .collect();
            }
        }
        _ => {}
    }
    if r.drag_stopped() {
        app.tools.drag = Drag::None;
        app.editor.commit();
    }
    if r.clicked() {
        let add = ui.input(|i| i.modifiers.shift);
        match over_node {
            Some(n) if add => {
                if let Some(i) = app.tools.nodes.iter().position(|x| *x == n) {
                    app.tools.nodes.remove(i);
                } else {
                    app.tools.nodes.push(n)
                }
            }
            Some(n) => app.tools.nodes = vec![n],
            None if nearest.is_none() => app.tools.nodes.clear(),
            None => {}
        }
    }
    if let Some((id, ci, si, t, _)) = nearest
        && over_node.is_none()
    {
        if let Some((_, m, path)) = list.iter().find(|l| l.0 == id) {
            let (a, s, b) = path.contours[ci].segment(si);
            p.circle_filled(v.to_screen(*m * s.eval(a, b, t)), 3.0, theme::SAFE);
        }
        if r.double_clicked() {
            edit_contours(app, "Insert node", None, id, |p| Ok(edit::insert_node(&mut p.contours[ci], si, t).map(drop)?));
        }
    }
    if ui.ctx().memory(|m| m.focused()).is_some_and(|f| f != r.id) {
        return;
    }
    let pressed = |k| ui.input(|i| i.key_pressed(k) && i.modifiers.is_none());
    if let Some((id, ci, si, t, _)) = nearest {
        for (k, label, what) in
            [(Key::I, "Insert node", 0), (Key::M, "Insert midpoint", 1), (Key::L, "Segment to line", 2), (Key::U, "Segment to curve", 3)]
        {
            if pressed(k) {
                edit_contours(app, label, None, id, |p| {
                    let c = &mut p.contours[ci];
                    match what {
                        0 => edit::insert_node(c, si, t).map(drop)?,
                        1 => edit::insert_node(c, si, 0.5).map(drop)?,
                        2 => edit::segment_to_line(c, si)?,
                        _ => edit::segment_to_curve(c, si)?,
                    }
                    Ok(())
                });
            }
        }
    }
    if over_node.is_some() && app.tools.nodes.is_empty() {
        app.tools.nodes.extend(over_node);
    }
    for (k, a) in [
        (Key::D, NodeAction::Delete),
        (Key::Delete, NodeAction::Delete),
        (Key::S, NodeAction::Smooth),
        (Key::C, NodeAction::Corner),
        (Key::B, NodeAction::Break),
        (Key::A, NodeAction::AlignX),
    ] {
        if pressed(k) && !app.tools.nodes.is_empty() {
            node_action(app, a);
        }
    }
    r.context_menu(|ui| {
        for (a, key, en) in [
            (NodeAction::Delete, "node-delete", "Delete nodes"),
            (NodeAction::Smooth, "node-smooth", "Make smooth"),
            (NodeAction::Corner, "node-corner", "Make corner"),
            (NodeAction::Break, "node-break", "Break path here"),
            (NodeAction::AlignX, "node-align-x", "Align vertically"),
            (NodeAction::AlignY, "node-align-y", "Align horizontally"),
        ] {
            if ui
                .add_enabled(!app.tools.nodes.is_empty(), egui::Button::new(tr(key, en)))
                .on_disabled_hover_text(tr("node-none", "Select nodes first"))
                .clicked()
            {
                node_action(app, a);
                ui.close();
            }
        }
    });
}
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum NodeAction {
    Delete,
    Smooth,
    Corner,
    Break,
    AlignX,
    AlignY,
}
pub fn node_action(app: &mut App, a: NodeAction) {
    let sel = std::mem::take(&mut app.tools.nodes);
    let mut ids: Vec<ShapeId> = sel.iter().map(|s| s.0).collect();
    ids.dedup();
    for id in ids {
        let mine: Vec<_> = sel.iter().filter(|s| s.0 == id).copied().collect();
        edit_contours(app, "Edit nodes", None, id, |p| {
            for ci in (0..p.contours.len()).rev() {
                let nodes: Vec<NodeId> = mine.iter().filter(|m| m.1 == ci).map(|m| m.2).collect();
                if nodes.is_empty() {
                    continue;
                }
                let c = &mut p.contours[ci];
                match a {
                    NodeAction::Delete => {
                        let mut alive = true;
                        for n in nodes {
                            alive = alive && edit::delete_node(c, n)?;
                        }
                        if !alive {
                            p.contours.remove(ci);
                        }
                    }
                    NodeAction::Smooth => nodes.iter().try_for_each(|n| edit::make_smooth(c, *n))?,
                    NodeAction::Corner => nodes.iter().try_for_each(|n| edit::make_corner(c, *n))?,
                    NodeAction::Break => edit::break_at(p, ci, nodes[0])?,
                    NodeAction::AlignX | NodeAction::AlignY => edit::align_nodes(c, &nodes, a == NodeAction::AlignX)?,
                }
            }
            if p.is_empty() {
                Err(DocumentError::Invalid("this would delete the whole path; delete the shape instead".into()))
            } else {
                Ok(())
            }
        });
    }
    if !matches!(a, NodeAction::Delete | NodeAction::Break) {
        app.tools.nodes = sel;
    }
}
fn measure(app: &mut App, r: &egui::Response, p: &egui::Painter, world: Point, at: Point) {
    if r.drag_started_by(egui::PointerButton::Primary) {
        app.tools.drag = Drag::Draw(at);
    }
    if let Drag::Draw(a) = app.tools.drag {
        app.tools.measured = Some((a, at));
        if r.drag_stopped() {
            app.tools.drag = Drag::None;
        }
    }
    let u = app.editor.project().units;
    let f = |x: f64| format!("{:.3} {}", u.from_mm(x), u.suffix());
    if let Some((a, b)) = app.tools.measured {
        let (sa, sb) = (app.view.to_screen(a), app.view.to_screen(b));
        p.line_segment([sa, sb], Stroke::new(2.0, theme::EMBER));
        p.line_segment([sa, pos2(sb.x, sa.y)], Stroke::new(1.0, theme::EMBER.gamma_multiply(0.5)));
        p.line_segment([pos2(sb.x, sa.y), sb], Stroke::new(1.0, theme::EMBER.gamma_multiply(0.5)));
        let d = b - a;
        app.status = format!(
            "{}: {}   ΔX {}   ΔY {}   {:.2}°",
            tr("measure-distance", "Distance"),
            f(d.hypot()),
            f(d.x.abs()),
            f(d.y.abs()),
            d.atan2().to_degrees()
        );
    } else {
        let proj = app.editor.project().clone();
        if let Some(s) = app.scene.hit(&proj, world, HIT as f64 / app.view.scale, |_| true).and_then(|i| proj.find(i))
            && let Ok(w) = app.with_resolver(|r| world_path(r, s))
            && let Some(b) = w.bounds()
        {
            let area: f64 = w.contours.iter().filter(|c| c.closed).map(|c| c.signed_area()).sum::<f64>().abs();
            app.status = format!(
                "{}: {} × {}   {} {}   {} {:.1} mm²",
                s.label(),
                f(b.width()),
                f(b.height()),
                tr("measure-length", "length"),
                f(w.length()),
                tr("measure-area", "area"),
                area
            );
        }
    }
}
fn tabs(app: &mut App, r: &egui::Response, p: &egui::Painter, world: Point) {
    let proj = app.editor.project().clone();
    let v = app.view;
    let mut near: Option<(ShapeId, usize, f64, f64)> = None;
    for s in proj.shapes.iter().filter(|s| s.visible && !s.locked && !s.is_container() && !s.is_raster()) {
        let Some(l) = app.scene.get(s.id).and_then(|x| x.leaves.first()) else { continue };
        for (ci, pl) in l.lines.iter().enumerate() {
            let total = pl.length();
            for t in s.tabs.iter().filter(|t| t.contour == ci) {
                if let Some((q, d)) = pl.at_length(t.at * total) {
                    let (n, c) = (Vec2::new(-d.y, d.x), v.to_screen(q));
                    let e = vec2(n.x as f32, -n.y as f32) * 7.0;
                    p.line_segment([c - e, c + e], Stroke::new(4.0, theme::SAFE));
                }
            }
            let mut acc = 0.0;
            for (a, b) in pl.edges() {
                let (len, d) = (a.distance(b), crate::scene::seg_dist(world, a, b));
                if near.is_none_or(|n| d < n.3) {
                    let t = if len > 0.0 { ((world - a).dot(b - a) / (len * len)).clamp(0.0, 1.0) } else { 0.0 };
                    near = Some((s.id, ci, (acc + t * len) / total.max(1e-9), d));
                }
                acc += len;
            }
        }
    }
    if let Some((id, contour, at, d)) = near
        && d * v.scale < 12.0
        && r.clicked()
    {
        app.edit("Edit tabs", |p, _| {
            let s = p.find_mut(id)?;
            match s.tabs.iter().position(|t| t.contour == contour && (t.at - at).abs() < 0.01) {
                Some(i) => {
                    s.tabs.remove(i);
                }
                None => s.tabs.push(TabPosition { contour, at }),
            }
            // Tabs are only cut when the operation uses them.
            let op = s.operation;
            if let Some(o) = op {
                for l in &mut p.operation_mut(o)?.layers {
                    if l.mode == ProcessMode::Line {
                        l.tabs.enabled = true;
                    }
                }
            }
            Ok(())
        });
    }
}
fn start(app: &mut App, r: &egui::Response, p: &egui::Painter, raw: Pos2, keys: egui::Modifiers) {
    let list = paths(app);
    let v = app.view;
    if list.is_empty() {
        if r.clicked() {
            let proj = app.editor.project().clone();
            let hit = app.scene.hit(&proj, v.to_world(raw), HIT as f64 / v.scale, |_| false);
            app.editor.select(hit.into_iter().collect());
        }
        return;
    }
    for (id, m, path) in &list {
        for (ci, c) in path.contours.iter().enumerate() {
            let col = if c.explicit_start { theme::SAFE } else { theme::WARN };
            if let (Some(s), Some((a, seg, b))) = (c.start(), (c.segment_count() > 0).then(|| c.segment(0))) {
                let d = *m * seg.eval(a, b, 0.05) - *m * s;
                let (q, d) = (v.to_screen(*m * s), if d.hypot() > 0.0 { d.normalize() } else { d });
                p.arrow(q, vec2(d.x as f32, -d.y as f32) * 26.0, Stroke::new(2.5, col));
                p.circle_filled(q, 4.0, col);
            }
            for n in &c.nodes {
                let q = v.to_screen(*m * n.p);
                p.circle_stroke(q, 3.0, Stroke::new(1.0, col));
                if q.distance(raw) <= HIT && r.clicked() {
                    let (id, nid) = (*id, n.id);
                    edit_contours(app, "Start point", None, id, |p| {
                        let c = &mut p.contours[ci];
                        if keys.alt {
                            c.explicit_start = false
                        } else if keys.shift {
                            c.reverse()
                        } else {
                            c.set_start(nid)?
                        }
                        Ok(())
                    });
                    return;
                }
            }
        }
    }
}
fn trim(app: &mut App, r: &egui::Response, world: Point) {
    if !r.clicked() {
        return;
    }
    let proj = app.editor.project().clone();
    let Some(id) = app.scene.hit(&proj, world, HIT as f64 * 1.5 / app.view.scale, |_| false) else { return };
    let Some(s) = proj.find(id) else { return };
    let extend = app.tool == Tool::Extend;
    let r = app.with_resolver(|r| -> taglio_document::Result<PathData> {
        let mut cutters = vec![];
        for o in proj.shapes.iter().filter(|o| o.id != id && o.visible) {
            if let Ok(p) = world_path(r, o) {
                cutters.push(p);
            }
        }
        let t = world_path(r, s)?;
        Ok(if extend { edit::extend(&t, &cutters, world)? } else { edit::trim(&t, &cutters, world)? })
    });
    let Some(path) = app.report(r) else { return };
    app.edit(if extend { "Extend" } else { "Trim" }, |p, _| {
        if path.is_empty() {
            p.shapes.retain(|s| s.id != id);
            return Ok(());
        }
        let s = p.find_mut(id)?;
        let op = {
            let mut o = None;
            s.walk(&mut |x| o = o.or(x.operation));
            o
        };
        s.kind = ShapeKind::Path { path: Arc::new(path) };
        s.operation = op;
        s.transform = Affine::IDENTITY;
        Ok(())
    });
}
fn fillet(app: &mut App, r: &egui::Response, raw: Pos2) {
    if !r.clicked() {
        return;
    }
    let v = app.view;
    let radius = app.tools.fillet_radius;
    let proj = app.editor.project().clone();
    let mut best: Option<(f32, ShapeId, usize, NodeId, f64)> = None;
    for s in proj.shapes.iter().filter(|s| s.visible && !s.locked && !s.is_container() && !s.is_raster()) {
        let path = app.with_resolver(|r| r.outline(s, &r.vars));
        for (ci, c) in path.iter().flat_map(|p| p.contours.iter().enumerate()) {
            for n in &c.nodes {
                let d = v.to_screen(s.transform * n.p).distance(raw);
                if d < 12.0 && best.is_none_or(|b| d < b.0) {
                    best = Some((d, s.id, ci, n.id, s.transform.determinant().abs().sqrt()));
                }
            }
        }
    }
    let Some((_, id, ci, n, scale)) = best else { return app.info(tr("fillet-none", "Click closer to a corner.")) };
    let prov = app.text.clone();
    let now = app.now();
    app.edit("Round corner", |p, _| {
        let r = taglio_document::resolve::Resolver::new(&*prov, p, &now);
        let mut s = r.to_path(p.find(id).ok_or(DocumentError::NoSuchShape)?)?;
        if let ShapeKind::Path { path } = &mut s.kind {
            edit::fillet(&mut Arc::make_mut(path).contours[ci], radius / scale, Some(n))?;
        }
        *p.find_mut(id)? = s;
        Ok(())
    });
}
fn mirror(app: &mut App, r: &egui::Response, p: &egui::Painter, at: Point) {
    if r.drag_started_by(egui::PointerButton::Primary) {
        app.tools.drag = Drag::Draw(at);
    }
    if let Drag::Draw(a) = app.tools.drag {
        p.line_segment([app.view.to_screen(a), app.view.to_screen(at)], Stroke::new(2.0, theme::EMBER));
        if r.drag_stopped() {
            app.tools.drag = Drag::None;
            let m = warp::mirror(a, at).map_err(DocumentError::from);
            if let Some(m) = app.report(m) {
                app.apply(|e| e.transform_selection(m, "Mirror", None));
            }
        }
    }
}
fn two_point(app: &mut App, r: &egui::Response, p: &egui::Painter, at: Point, rotate_only: bool) {
    if let Some(a) = app.tools.points.first().copied() {
        p.circle_filled(app.view.to_screen(a), 5.0, theme::EMBER);
        if r.drag_started_by(egui::PointerButton::Primary) {
            app.tools.serial += 1;
            app.tools.drag = Drag::TwoPoint { a, from: at, done: Affine::IDENTITY };
        }
    } else if r.clicked() {
        app.tools.points = vec![at];
    }
    if let Drag::TwoPoint { a, from, done } = app.tools.drag {
        let (u, v) = (from - a, at - a);
        if u.hypot() > 1e-6 && v.hypot() > 1e-6 {
            let s = if rotate_only { 1.0 } else { v.hypot() / u.hypot() };
            let to =
                Affine::translate(a.to_vec2()) * Affine::rotate(v.atan2() - u.atan2()) * Affine::scale(s) * Affine::translate(-a.to_vec2());
            let key = format!("two{}", app.tools.serial);
            app.apply(|e| e.transform_selection(to * done.inverse(), "Two-point transform", Some(&key)));
            app.tools.drag = Drag::TwoPoint { a, from, done: to };
            p.line_segment([app.view.to_screen(a), app.view.to_screen(at)], Stroke::new(1.5, theme::EMBER));
        }
        if r.drag_stopped() {
            app.tools.drag = Drag::None;
            app.tools.points.clear();
            app.editor.commit();
        }
    }
}
fn center(app: &mut App, r: &egui::Response, p: &egui::Painter, at: Point) {
    if r.clicked() {
        if app.tools.points.len() == 3 {
            app.tools.points.clear();
        }
        app.tools.points.push(at);
    }
    for q in &app.tools.points {
        p.circle_filled(app.view.to_screen(*q), 4.0, theme::EMBER);
    }
    if let [a, b, c] = app.tools.points[..] {
        match taglio_production::center::circle_from_3(a, b, c) {
            Ok((o, rad)) => {
                p.circle_stroke(app.view.to_screen(o), (rad * app.view.scale) as f32, Stroke::new(1.5, theme::EMBER));
                p.circle_filled(app.view.to_screen(o), 4.0, theme::SAFE);
                let u = app.editor.project().units;
                app.status = format!(
                    "{} X {:.3}  Y {:.3}  Ø {:.3} {}",
                    tr("center-result", "Centre"),
                    u.from_mm(o.x),
                    u.from_mm(o.y),
                    u.from_mm(rad * 2.0),
                    u.suffix()
                );
            }
            Err(e) => app.status = e.to_string(),
        }
    }
}
fn warp_tool(app: &mut App, ui: &Ui, r: &egui::Response, p: &egui::Painter, raw: Pos2, at: Point) {
    let Some(b) = app.scene.bounds(app.editor.selection().iter().copied()) else {
        app.status = tr("warp-select", "Select the shapes to warp first.").into_owned();
        return;
    };
    let four = app.tool == Tool::Warp;
    if app.tools.grid.is_empty() {
        app.tools.warp_bounds = b;
        app.tools.grid = if four {
            vec![Point::new(b.x0, b.y0), Point::new(b.x1, b.y0), Point::new(b.x1, b.y1), Point::new(b.x0, b.y1)]
        } else {
            warp::grid16(b).to_vec()
        };
    }
    let v = app.view;
    let hit = app.tools.grid.iter().position(|g| v.to_screen(*g).distance(raw) < HIT + 2.0);
    if r.drag_started_by(egui::PointerButton::Primary)
        && let Some(i) = hit
    {
        app.tools.drag = Drag::Control(i);
    }
    if let Drag::Control(i) = app.tools.drag {
        app.tools.grid[i] = at;
        if r.drag_stopped() {
            app.tools.drag = Drag::None;
        }
    }
    let (wb, g) = (app.tools.warp_bounds, app.tools.grid.clone());
    let f = |p: &PathData| -> Option<PathData> {
        let step = (wb.width().max(wb.height()) / 60.0).max(0.2);
        if four {
            Some(warp::warp4(p, wb, g.clone().try_into().ok()?, step))
        } else {
            Some(warp::deform16(p, wb, &g.clone().try_into().ok()?, step))
        }
    };
    for id in app.editor.selection() {
        for l in app.scene.get(*id).iter().flat_map(|s| &s.leaves).take(200) {
            for q in f(&l.path).iter().flat_map(|p| p.flatten(0.2)) {
                p.add(EShape::line(
                    q.pts.iter().chain(q.closed.then(|| &q.pts[0])).map(|q| v.to_screen(*q)).collect(),
                    Stroke::new(1.0, theme::EMBER),
                ));
            }
        }
    }
    for q in &g {
        p.circle(v.to_screen(*q), 5.0, Color32::WHITE, Stroke::new(2.0, theme::EMBER));
    }
    if ui.input(|i| i.key_pressed(Key::Enter)) {
        app.map_selection("Warp", |p| f(p).ok_or_else(|| "internal grid error".to_string()));
        app.tools.reset();
        app.tool = Tool::Select;
    }
}
