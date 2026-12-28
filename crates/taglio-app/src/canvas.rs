//! Central drawing surface: view transform, painting and tool dispatch.
use crate::app::App;
use crate::scene::SceneLeaf;
use crate::theme::{self, on_page};
use crate::tools::{self, Tool};
use eframe::egui::{self, Color32, Pos2, Sense, Shape, Stroke, Ui, pos2, vec2};
use taglio_document::geometry::{Point, Rect};
use taglio_document::*;

#[derive(Debug, Clone, Copy)]
pub struct View {
    pub center: Point,
    /// Screen points per millimetre.
    pub scale: f64,
    pub rect: egui::Rect,
}
impl Default for View {
    fn default() -> Self {
        Self { center: Point::new(200., 200.), scale: 1.5, rect: egui::Rect::from_min_size(Pos2::ZERO, vec2(800., 600.)) }
    }
}
impl View {
    pub fn to_screen(&self, p: Point) -> Pos2 {
        let c = self.rect.center();
        pos2(c.x + ((p.x - self.center.x) * self.scale) as f32, c.y - ((p.y - self.center.y) * self.scale) as f32)
    }
    pub fn to_world(&self, p: Pos2) -> Point {
        let c = self.rect.center();
        Point::new(self.center.x + (p.x - c.x) as f64 / self.scale, self.center.y - (p.y - c.y) as f64 / self.scale)
    }
    pub fn visible(&self) -> Rect {
        Rect::from_points(self.to_world(self.rect.left_bottom()), self.to_world(self.rect.right_top()))
    }
    pub fn rect_to_screen(&self, r: Rect) -> egui::Rect {
        egui::Rect::from_two_pos(self.to_screen(Point::new(r.x0, r.y0)), self.to_screen(Point::new(r.x1, r.y1)))
    }
    pub fn zoom_at(&mut self, at: Pos2, f: f64) {
        let w = self.to_world(at);
        self.scale = (self.scale * f).clamp(0.01, 2000.0);
        let n = self.to_world(at);
        self.center += w - n;
    }
    pub fn frame(&mut self, r: Rect) {
        let (w, h) = (r.width().max(0.5), r.height().max(0.5));
        self.scale =
            ((self.rect.width() as f64 - 60.0).max(50.0) / w).min((self.rect.height() as f64 - 60.0).max(50.0) / h).clamp(0.01, 2000.0);
        self.center = r.center();
    }
}
/// A readable grid step for the current zoom, based on the document's spacing.
pub fn grid_step(spacing: f64, scale: f64) -> f64 {
    let mut s = spacing.max(0.01);
    while s * scale < 9.0 {
        s *= if (s / spacing).log10().fract().abs() < 1e-6 { 5.0 } else { 2.0 };
    }
    s
}
pub fn show(app: &mut App, ui: &mut Ui) {
    let (resp, painter) = ui.allocate_painter(ui.available_size(), Sense::click_and_drag());
    resp.widget_info(|| egui::WidgetInfo::labeled(egui::accesskit::Role::Canvas, true, "Drawing canvas"));
    app.view.rect = resp.rect;
    if std::mem::take(&mut app.frame_page) {
        app.view.frame(app.editor.project().workspace_rect());
    }
    app.refresh_scene();
    navigate(app, ui, &resp);
    let dark = ui.visuals().dark_mode;
    background(app, &painter, dark);
    crate::overlays::below(app, &painter);
    artwork(app, &painter, dark);
    crate::overlays::above(app, &painter);
    tools::run(app, ui, &resp, &painter);
    rulers(app, &painter, ui);
}
fn navigate(app: &mut App, ui: &Ui, r: &egui::Response) {
    if r.dragged_by(egui::PointerButton::Middle)
        || (r.dragged_by(egui::PointerButton::Primary) && ui.input(|i| i.key_down(egui::Key::Space)))
    {
        let d = r.drag_delta();
        app.view.center -= taglio_document::geometry::Vec2::new(d.x as f64, -d.y as f64) / app.view.scale;
    }
    if let Some(p) = r.hover_pos() {
        let (scroll, zoom, shift) = ui.input(|i| (i.smooth_scroll_delta(), i.zoom_delta(), i.modifiers.shift));
        if zoom != 1.0 {
            app.view.zoom_at(p, zoom as f64);
        } else if shift && scroll != egui::Vec2::ZERO {
            app.view.center -= taglio_document::geometry::Vec2::new((scroll.x + scroll.y) as f64, 0.0) / app.view.scale;
        } else if scroll.y != 0.0 {
            app.view.zoom_at(p, (scroll.y as f64 * 0.004).exp());
        }
    }
}
fn background(app: &App, p: &egui::Painter, dark: bool) {
    let c = theme::canvas(dark);
    let (v, proj) = (&app.view, app.editor.project());
    p.rect_filled(v.rect, 0.0, c.outside);
    let page = v.rect_to_screen(proj.workspace_rect());
    p.rect_filled(page, 0.0, c.page);
    if proj.grid.visible {
        let step = grid_step(proj.grid.spacing, v.scale);
        let vis = v.visible().intersect(proj.workspace_rect());
        if vis.width() > 0.0 && vis.height() > 0.0 {
            let lines = |lo: f64, hi: f64, vertical: bool| {
                for k in (lo / step).ceil() as i64..=(hi / step).floor() as i64 {
                    let x = k as f64 * step;
                    let col = if k % 5 == 0 { c.grid_major } else { c.grid };
                    let (a, b) = if vertical {
                        (Point::new(x, vis.y0), Point::new(x, vis.y1))
                    } else {
                        (Point::new(vis.x0, x), Point::new(vis.x1, x))
                    };
                    p.line_segment([v.to_screen(a), v.to_screen(b)], Stroke::new(1.0, col));
                }
            };
            lines(vis.x0, vis.x1, true);
            lines(vis.y0, vis.y1, false);
        }
    }
    p.rect_stroke(page, 0.0, Stroke::new(1.5, c.border), egui::StrokeKind::Outside);
    for g in &proj.guides {
        let q = v.to_screen(Point::new(g.pos, g.pos));
        let l = if g.vertical {
            [pos2(q.x, v.rect.top()), pos2(q.x, v.rect.bottom())]
        } else {
            [pos2(v.rect.left(), q.y), pos2(v.rect.right(), q.y)]
        };
        p.line_segment(l, Stroke::new(1.0, c.guide));
    }
}
/// Outline as screen polylines, thinned to what is visible at this zoom.
pub fn polylines(v: &View, l: &SceneLeaf, st: Stroke, out: &mut Vec<Shape>) {
    for pl in &l.lines {
        let mut pts: Vec<Pos2> = Vec::with_capacity(pl.pts.len().min(4096) + 1);
        for q in &pl.pts {
            let s = v.to_screen(*q);
            if pts.last().is_none_or(|l| (l.x - s.x).abs() + (l.y - s.y).abs() > 0.7) {
                pts.push(s);
            }
        }
        match (pts.len(), pl.closed) {
            (0, _) => {}
            (1, _) => out.push(Shape::circle_filled(pts[0], 0.6, st.color)),
            (_, true) => out.push(Shape::closed_line(pts, st)),
            _ => out.push(Shape::line(pts, st)),
        }
    }
}
fn artwork(app: &mut App, p: &egui::Painter, dark: bool) {
    let proj = app.editor.project().clone();
    let v = app.view;
    let vis = v.visible();
    let mut shapes: Vec<Shape> = vec![];
    let filled = app.filled_view;
    for s in proj.shapes.iter().filter(|s| s.visible) {
        let Some(sc) = app.scene.get(s.id) else { continue };
        if sc.bounds.is_none_or(|b| b.x1 < vis.x0 || b.x0 > vis.x1 || b.y1 < vis.y0 || b.y0 > vis.y1) {
            continue;
        }
        let selected = app.editor.selection().contains(&s.id);
        for l in &sc.leaves {
            let op = l.operation.and_then(|o| proj.operation(o));
            if op.is_some_and(|o| !o.visible) {
                continue;
            }
            let mut col = op.map_or(Color32::from_gray(150), |o| on_page(o.color, dark));
            if op.is_some_and(|o| !o.output) || l.locked {
                col = col.gamma_multiply(0.45);
            }
            if let Some(kind) = &l.raster {
                if let Some(t) = app.textures.get(l.id, kind, &proj, p.ctx()) {
                    let m = textured(&v, l, kind, t);
                    if dark {
                        // Burnt dots are dark; on a dark page they need material behind them.
                        let paper = m.vertices.iter().map(|q| q.pos).collect();
                        shapes.push(Shape::convex_polygon(paper, Color32::from_rgb(196, 186, 170), Stroke::NONE));
                    }
                    shapes.push(Shape::mesh(m));
                }
            } else if (filled || op.is_some_and(Operation::fills)) && l.error.is_none() {
                let (vert, idx) = l.triangles();
                let o = l.bounds.center();
                let mut m = egui::Mesh::default();
                let c = if filled { col.gamma_multiply(0.75) } else { col.gamma_multiply(0.22) };
                m.vertices = vert
                    .iter()
                    .map(|q| egui::epaint::Vertex {
                        pos: v.to_screen(Point::new(o.x + q[0] as f64, o.y + q[1] as f64)),
                        uv: egui::epaint::WHITE_UV,
                        color: c,
                    })
                    .collect();
                m.indices = idx.clone();
                shapes.push(Shape::mesh(m));
            }
            if l.error.is_some() {
                polylines(&v, l, Stroke::new(1.5, theme::DANGER), &mut shapes);
                let r = v.rect_to_screen(l.bounds);
                p.text(r.center(), egui::Align2::CENTER_CENTER, "!", egui::FontId::proportional(14.0), theme::DANGER);
                continue;
            }
            let w = if selected { 2.0 } else { 1.2 };
            if !filled || selected || l.lines.iter().any(|l| !l.closed) {
                polylines(&v, l, Stroke::new(w, if l.raster.is_some() { col.gamma_multiply(0.6) } else { col }), &mut shapes);
            }
        }
    }
    p.extend(shapes);
}
fn textured(v: &View, l: &SceneLeaf, kind: &ShapeKind, t: egui::TextureId) -> egui::Mesh {
    let (w, h) = match kind {
        ShapeKind::Bitmap(b) => (b.width, b.height),
        ShapeKind::Model(m) => (m.width, m.height),
        _ => (0.0, 0.0),
    };
    let mut m = egui::Mesh::with_texture(t);
    for (x, y, u, w2) in [(-w, h, 0.0, 0.0), (w, h, 1.0, 0.0), (w, -h, 1.0, 1.0), (-w, -h, 0.0, 1.0)] {
        m.vertices.push(egui::epaint::Vertex {
            pos: v.to_screen(l.transform * Point::new(x / 2.0, y / 2.0)),
            uv: pos2(u, w2),
            color: Color32::WHITE,
        });
    }
    m.indices = vec![0, 1, 2, 0, 2, 3];
    m
}
fn rulers(app: &App, p: &egui::Painter, ui: &Ui) {
    const W: f32 = 18.0;
    let v = &app.view;
    let u = app.editor.project().units;
    let vis = ui.visuals();
    let (bg, fg) = (vis.panel_fill, vis.weak_text_color());
    let r = v.rect;
    p.rect_filled(egui::Rect::from_min_size(r.min, vec2(r.width(), W)), 0.0, bg);
    p.rect_filled(egui::Rect::from_min_size(r.min, vec2(W, r.height())), 0.0, bg);
    let unit = u.to_mm(1.0);
    let mut step = unit;
    while step * v.scale < 55.0 {
        step *= if ((step / unit).log10().fract()).abs() < 0.01 {
            2.0
        } else if ((step / unit / 2.0).log10().fract()).abs() < 0.01 {
            2.5
        } else {
            2.0
        };
    }
    while step * v.scale > 160.0 {
        step /= 2.0;
    }
    let world = v.visible();
    let font = egui::FontId::proportional(9.0);
    let name = |x: f64| {
        if x.abs() < 1e-9 {
            "0".to_owned()
        } else {
            let s = format!("{:.3}", u.from_mm(x));
            s.trim_end_matches('0').trim_end_matches('.').to_owned()
        }
    };
    for k in (world.x0 / step).floor() as i64..=(world.x1 / step).ceil() as i64 {
        let x = v.to_screen(Point::new(k as f64 * step, 0.0)).x;
        if x > r.left() + W {
            p.line_segment([pos2(x, r.top() + W - 6.0), pos2(x, r.top() + W)], Stroke::new(1.0, fg));
            p.text(pos2(x + 2.0, r.top() + 1.0), egui::Align2::LEFT_TOP, name(k as f64 * step), font.clone(), fg);
        }
    }
    for k in (world.y0 / step).floor() as i64..=(world.y1 / step).ceil() as i64 {
        let y = v.to_screen(Point::new(0.0, k as f64 * step)).y;
        if y > r.top() + W {
            p.line_segment([pos2(r.left() + W - 6.0, y), pos2(r.left() + W, y)], Stroke::new(1.0, fg));
            let g = p.layout_no_wrap(name(k as f64 * step), font.clone(), fg);
            p.add(egui::epaint::TextShape::new(pos2(r.left() + 2.0, y - 2.0), g, fg).with_angle(-std::f32::consts::FRAC_PI_2));
        }
    }
    p.rect_filled(egui::Rect::from_min_size(r.min, vec2(W, W)), 0.0, bg);
    if let Some(m) = app.cursor {
        let s = v.to_screen(m);
        p.line_segment([pos2(s.x, r.top()), pos2(s.x, r.top() + W)], Stroke::new(1.0, theme::EMBER));
        p.line_segment([pos2(r.left(), s.y), pos2(r.left() + W, s.y)], Stroke::new(1.0, theme::EMBER));
    }
}
/// Used by tools that need to know whether the pointer is over the ruler.
pub fn on_ruler(v: &View, p: Pos2) -> Option<bool> {
    if p.x < v.rect.left() + 18.0 {
        Some(true)
    } else if p.y < v.rect.top() + 18.0 {
        Some(false)
    } else {
        None
    }
}
pub fn cursor_for(t: &Tool) -> egui::CursorIcon {
    match t {
        Tool::Select => egui::CursorIcon::Default,
        Tool::Node => egui::CursorIcon::Default,
        Tool::Text => egui::CursorIcon::Text,
        _ => egui::CursorIcon::Crosshair,
    }
}
