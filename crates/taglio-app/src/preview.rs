//! Time-based preview of the plan. The picture is drawn step by step into an image, so that plans
//! with millions of moves stay responsive.
use crate::app::App;
use crate::canvas::View;
use crate::i18n::tr;
use crate::theme;
use eframe::egui::{self, Color32, ColorImage, Sense, TextureHandle, TextureOptions, Ui, pos2, vec2};
use std::time::{Duration, Instant};
use taglio_document::geometry::Point;
use taglio_document::plan::{MoveKind, Severity, ToolpathPlan};
use taglio_planner::preview as pv;

pub struct PreviewState {
    time: f64,
    playing: bool,
    speed: f64,
    travel: bool,
    shade: bool,
    view: View,
    fit: bool,
    image: Option<ColorImage>,
    tex: Option<TextureHandle>,
    /// Moves already in the picture, and what the picture was made for.
    drawn: usize,
    key: String,
}
impl Default for PreviewState {
    fn default() -> Self {
        Self {
            time: f64::MAX,
            playing: false,
            speed: 10.0,
            travel: false,
            shade: true,
            view: View::default(),
            fit: true,
            image: None,
            tex: None,
            drawn: 0,
            key: String::new(),
        }
    }
}
impl PreviewState {
    pub fn reset(&mut self, p: &ToolpathPlan) {
        self.time = p.stats.total_s().max(p.times.last().copied().unwrap_or(0.0));
        self.playing = false;
        self.fit = true;
        self.key.clear();
    }
}
/// `75` becomes `1:15`.
pub fn time(s: f64) -> String {
    let s = s.max(0.0).round() as u64;
    if s >= 3600 { format!("{}:{:02}:{:02}", s / 3600, s / 60 % 60, s % 60) } else { format!("{}:{:02}", s / 60, s % 60) }
}
pub fn open(a: &mut App) {
    a.request_plan(Some(Box::new(|a| crate::panels::focus(a, crate::panels::Tab::Preview))));
}
fn line(img: &mut ColorImage, a: (f32, f32), b: (f32, f32), c: Color32) {
    let (w, h) = (img.resolution()[0] as f32, img.resolution()[1] as f32);
    // Clip to the picture (Liang-Barsky).
    let (dx, dy) = (b.0 - a.0, b.1 - a.1);
    let (mut t0, mut t1) = (0.0f32, 1.0f32);
    for (p, q) in [(-dx, a.0), (dx, w - 1.0 - a.0), (-dy, a.1), (dy, h - 1.0 - a.1)] {
        if p == 0.0 {
            if q < 0.0 {
                return;
            }
        } else if p < 0.0 {
            t0 = t0.max(q / p);
        } else {
            t1 = t1.min(q / p);
        }
    }
    if t0 > t1 || !(dx.is_finite() && dy.is_finite()) {
        return;
    }
    let n = ((dx.abs().max(dy.abs())) * (t1 - t0)).ceil().max(1.0) as usize;
    for i in 0..=n {
        let t = t0 + (t1 - t0) * i as f32 / n as f32;
        let (x, y) = ((a.0 + dx * t).round() as usize, (a.1 + dy * t).round() as usize);
        if x < img.resolution()[0] && y < img.resolution()[1] {
            let w = img.resolution()[0];
            img.pixels_mut()[y * w + x] = c;
        }
    }
}
fn mix(bg: Color32, c: Color32, k: f32) -> Color32 {
    let f = |a: u8, b: u8| (f32::from(a) + (f32::from(b) - f32::from(a)) * k) as u8;
    Color32::from_rgb(f(bg.r(), c.r()), f(bg.g(), c.g()), f(bg.b(), c.b()))
}
/// Part of a pixel row that a thin line covers: many of them together give the tone of the picture
/// instead of a solid area. `amount` is 0..=1 and adds up until `c` is reached.
fn cover(img: &mut ColorImage, a: (f32, f32), b: (f32, f32), bg: Color32, c: Color32, amount: f32) {
    let (w, h) = (img.resolution()[0], img.resolution()[1]);
    let (dx, dy) = (b.0 - a.0, b.1 - a.1);
    let len = dx.hypot(dy);
    if !len.is_finite() || a.0.max(b.0) < -1.0 || a.1.max(b.1) < -1.0 || a.0.min(b.0) > w as f32 || a.1.min(b.1) > h as f32 {
        return;
    }
    let n = len.ceil().clamp(1.0, 20_000.0);
    let k = amount * len / n;
    // Rounded against the error of many small steps by a fixed pattern.
    let add = |v: u8, from: u8, to: u8, seed: usize| {
        let d = (f32::from(to) - f32::from(from)) * k;
        let q = (d.abs() + (seed.wrapping_mul(2_654_435_761) >> 8 & 0xff) as f32 / 256.0).floor() * d.signum();
        (f32::from(v) + q).clamp(f32::from(from.min(to)), f32::from(from.max(to))) as u8
    };
    for i in 0..n as usize {
        let t = (i as f32 + 0.5) / n;
        let (x, y) = ((a.0 + dx * t).round(), (a.1 + dy * t).round());
        if x >= 0.0 && y >= 0.0 && (x as usize) < w && (y as usize) < h {
            let (x, y) = (x as usize, y as usize);
            let seed = x.wrapping_mul(7919) ^ y.wrapping_mul(104_729) ^ (a.0.to_bits() as usize) ^ (a.1.to_bits() as usize).rotate_left(9);
            let p = &mut img.pixels_mut()[y * w + x];
            *p = Color32::from_rgb(add(p.r(), bg.r(), c.r(), seed), add(p.g(), bg.g(), c.g(), seed), add(p.b(), bg.b(), c.b(), seed));
        }
    }
}
/// Distance to the next line of the same picture in millimetres.
fn spacing(p: &ToolpathPlan, i: usize) -> f64 {
    let (a, b) = (p.from(i), p.moves[i].to);
    let d = b - a;
    let l = d.hypot();
    let near = p.moves.iter().enumerate().take(i + 9).skip(i.saturating_sub(8));
    near.filter(|(_, m)| m.block == p.moves[i].block && matches!(m.kind, MoveKind::Raster { .. }))
        .map(|(_, m)| if l > 0.0 { ((m.to - a).cross(d) / l).abs() } else { 0.0 })
        .filter(|d| *d > 1e-4)
        .fold(f64::INFINITY, f64::min)
}
struct Style {
    bg: Color32,
    travel: bool,
    shade: bool,
    dark: bool,
}
/// Draw move `i` up to `f` of its length.
fn draw(img: &mut ColorImage, p: &ToolpathPlan, i: usize, f: f64, at: &dyn Fn(Point) -> (f32, f32), s: &Style) {
    let m = &p.moves[i];
    let a = p.from(i);
    let color = p.blocks.get(m.block as usize).map_or(theme::EMBER, |b| theme::on_page(b.color, s.dark));
    let strength = |w: u16| if s.shade { 0.2 + 0.8 * f32::from(w) / 10_000.0 } else { 1.0 };
    match &m.kind {
        MoveKind::Rapid | MoveKind::Coast => {
            if s.travel {
                line(img, at(a), at(pv::point_on(p, i, f)), mix(s.bg, theme::DANGER, 0.6))
            }
        }
        MoveKind::Cut { power, bulge } => {
            let c = mix(s.bg, color, strength(*power));
            let n = if *bulge == 0.0 { 1 } else { 24 };
            let mut q = at(a);
            for k in 1..=n {
                let r = at(pv::point_on(p, i, f * k as f64 / n as f64));
                line(img, q, r, c);
                q = r;
            }
        }
        MoveKind::Raster { powers } => {
            let n = powers.len().max(1) as f64;
            let end = (n * f).ceil() as usize;
            let (o, x) = (at(Point::ZERO), at(Point::new(1.0, 0.0)));
            let per_mm = f64::from((x.0 - o.0).hypot(x.1 - o.1));
            let lines = (spacing(p, i) * per_mm).min(1.0) as f32;
            let mut k = 0;
            // Runs of equal power are one line.
            while k < end {
                let w = powers[k];
                let mut e = k + 1;
                while e < end && powers[e] == w {
                    e += 1;
                }
                if w > 0 {
                    let (q, r, c) =
                        (at(a.lerp(m.to, k as f64 / n)), at(a.lerp(m.to, (e as f64 / n).min(f))), mix(s.bg, color, strength(w)));
                    if lines < 1.0 {
                        cover(img, q, r, s.bg, c, lines);
                    } else {
                        line(img, q, r, c);
                    }
                }
                k = e;
            }
        }
        MoveKind::Dwell { .. } => {}
    }
}
pub fn panel(a: &mut App, ui: &mut Ui) {
    let Some(plan) = a.plan.clone() else {
        ui.vertical_centered(|ui| {
            ui.add_space(40.0);
            if a.busy("plan") {
                ui.spinner();
                ui.label(tr("planning", "Planning the job…"));
            } else {
                ui.label(tr("preview-none", "The preview shows how the machine will work."));
                let empty = a.editor.project().shapes.is_empty();
                if ui
                    .add_enabled(!empty, egui::Button::new(tr("preview-make", "Make preview")))
                    .on_disabled_hover_text(tr("why-empty", "The project is empty"))
                    .clicked()
                {
                    a.request_plan(None);
                }
            }
        });
        return;
    };
    let total = plan.times.last().copied().unwrap_or(0.0);
    let mut s = std::mem::take(&mut a.preview);
    s.time = s.time.clamp(0.0, total);
    if !a.plan_is_current() {
        ui.horizontal(|ui| {
            ui.colored_label(theme::WARN, tr("preview-old", "The design has changed since this preview."));
            if ui.add_enabled(!a.busy("plan"), egui::Button::new(tr("update", "Update"))).clicked() {
                a.request_plan(None);
            }
        });
    }
    ui.horizontal_wrapped(|ui| {
        if crate::icons::button(ui, "to-start", &tr("to-start", "To the start"), false, true).clicked() {
            s.time = 0.0;
        }
        if crate::icons::button(ui, "left", &tr("step-back", "One move back"), false, true).clicked() {
            s.time = pv::step(&plan, s.time, false, false);
        }
        if crate::icons::button(ui, if s.playing { "pause" } else { "play" }, &tr("play", "Play or pause"), false, true).clicked() {
            s.playing = !s.playing;
            if s.playing && s.time >= total {
                s.time = 0.0;
            }
        }
        if crate::icons::button(ui, "right", &tr("step-forward", "One move forward"), false, true).clicked() {
            s.time = pv::step(&plan, s.time, true, false);
        }
        if crate::icons::button(ui, "to-next", &tr("step-block", "To the next operation"), false, true).clicked() {
            s.time = pv::step(&plan, s.time, true, true);
        }
        egui::ComboBox::from_id_salt("speed").width(60.0).selected_text(format!("{}×", s.speed)).show_ui(ui, |ui| {
            for v in [0.25, 1.0, 5.0, 10.0, 50.0, 200.0, 1000.0] {
                ui.selectable_value(&mut s.speed, v, format!("{v}×"));
            }
        });
        ui.checkbox(&mut s.travel, tr("travel", "Show travel moves"));
        ui.checkbox(&mut s.shade, tr("shade", "Shade by power"));
        if ui.button(tr("zoom-page", "Zoom to page")).clicked() {
            s.fit = true;
        }
        if ui.button(tr("save-picture", "Save picture…")).clicked() {
            save(a, &s);
        }
    });
    ui.scope(|ui| {
        ui.spacing_mut().slider_width = (ui.available_width() - 190.0).max(80.0);
        ui.add(egui::Slider::new(&mut s.time, 0.0..=total.max(1e-3)).show_value(false));
        ui.label(format!("{} / ≈ {}", time(s.time), time(total)));
    });
    if s.playing {
        s.time += f64::from(ui.input(|i| i.stable_dt).min(0.1)) * s.speed;
        s.playing = s.time < total;
        ui.ctx().request_repaint();
    }
    let info = (ui.available_height() * 0.28).clamp(60.0, 170.0);
    let (resp, painter) =
        ui.allocate_painter(vec2(ui.available_width(), (ui.available_height() - info).max(80.0)), Sense::click_and_drag());
    s.view.rect = resp.rect;
    if s.fit {
        s.fit = false;
        if let Some(mut b) = plan.travel_bounds.or(plan.bounds) {
            let k = unroll(a);
            let z = plan.blocks.iter().map(|b| b.z * k);
            b.y0 += z.clone().fold(0.0, f64::min);
            b.y1 += z.fold(0.0, f64::max);
            s.view.frame(b);
        }
    }
    if resp.dragged() {
        let d = resp.drag_delta();
        s.view.center -= taglio_document::geometry::Vec2::new(f64::from(d.x) / s.view.scale, -f64::from(d.y) / s.view.scale);
    }
    if let Some(q) = resp.hover_pos() {
        let z = ui.input(|i| i.zoom_delta()) * (ui.input(|i| i.smooth_scroll_delta().y) / 200.0).exp();
        if z != 1.0 {
            s.view.zoom_at(q, f64::from(z));
        }
    }
    picture(a, &mut s, &plan, ui);
    if let Some(t) = &s.tex {
        painter.image(t.id(), resp.rect, egui::Rect::from_min_max(pos2(0.0, 0.0), pos2(1.0, 1.0)), Color32::WHITE);
    }
    let h = pv::at_time(&plan, s.time);
    if s.time < total {
        let turned = plan.moves.get(h.index).and_then(|m| plan.blocks.get(m.block as usize)).map_or(0.0, |b| b.z * unroll(a));
        painter.circle_filled(s.view.to_screen(Point::new(h.position.x, h.position.y + turned)), 4.0, theme::DANGER);
        if let Some(b) = plan.moves.get(h.index).and_then(|m| plan.blocks.get(m.block as usize)) {
            painter.text(
                resp.rect.left_top() + vec2(8.0, 6.0),
                egui::Align2::LEFT_TOP,
                format!("{} · {:.0} mm/s", b.operation_name, b.speed),
                egui::FontId::proportional(13.0),
                ui.visuals().text_color(),
            );
        }
    }
    egui::ScrollArea::vertical().auto_shrink([false, false]).show(ui, |ui| {
        let st = &plan.stats;
        ui.label(format!(
            "{} ≈ {}   {} {:.0} mm   {} {:.0} mm   {} {:.0} mm",
            tr("estimate", "Estimated time"),
            time(st.total_s()),
            tr("cutting", "Cutting"),
            st.cut_mm,
            tr("engraving", "Engraving"),
            st.engrave_mm,
            tr("travelling", "Travel"),
            st.rapid_mm
        ));
        crate::dialogs::diagnostics(a, ui, &plan, Severity::Info);
        egui::Grid::new("ops").striped(true).num_columns(5).show(ui, |ui| {
            for o in pv::per_operation(&plan) {
                ui.label(&o.name);
                ui.label(format!("{} × {}", o.passes, tr("passes", "passes")));
                ui.label(format!("{:.0} mm", o.cut_mm));
                ui.label(format!("≈ {}", time(o.seconds)));
                ui.end_row();
            }
        });
    });
    a.preview = s;
}
/// Millimetres on the surface per unit of Z if Z turns the object, otherwise zero. The strips are
/// marked one over the other in the middle of the lens; the preview shows them side by side.
fn unroll(a: &App) -> f64 {
    let r = &a.editor.project().rotary;
    if !r.enabled || r.axis != taglio_document::Axis::Z {
        return 0.0;
    }
    taglio_production::rotary::units_per_mm(r).map_or(0.0, |k| if r.mirror { -1.0 / k } else { 1.0 / k })
}
fn picture(a: &App, s: &mut PreviewState, plan: &ToolpathPlan, ui: &Ui) {
    let ppp = ui.ctx().pixels_per_point();
    let size =
        [(s.view.rect.width() * ppp).round().clamp(1.0, 4096.0) as usize, (s.view.rect.height() * ppp).round().clamp(1.0, 4096.0) as usize];
    let dark = ui.visuals().dark_mode;
    let bg = theme::canvas(dark).page;
    let h = pv::at_time(plan, s.time);
    let key = format!("{size:?}{:?}{}{}{}{dark}{}", s.view.center, s.view.scale, s.travel, s.shade, plan.plan_hash);
    // Going back or changing the view starts a new picture; going forward only adds to it.
    if key != s.key || h.index < s.drawn || s.image.is_none() {
        let mut img = ColorImage::filled(size, bg);
        let m = a.device().machine_bounds();
        if !plan.relative {
            let q =
                [Point::new(m.x0, m.y0), Point::new(m.x1, m.y0), Point::new(m.x1, m.y1), Point::new(m.x0, m.y1), Point::new(m.x0, m.y0)];
            let (v, o) = (s.view, s.view.rect.min);
            for w in q.windows(2) {
                let f = |p: Point| {
                    let r = (v.to_screen(p) - o) * ppp;
                    (r.x, r.y)
                };
                line(&mut img, f(w[0]), f(w[1]), theme::canvas(dark).border);
            }
        }
        s.image = Some(img);
        s.drawn = 0;
        s.key = key;
    }
    let (v, o) = (s.view, s.view.rect.min);
    let unroll = unroll(a);
    let at = |i: usize| {
        let d = plan.blocks.get(plan.moves[i].block as usize).map_or(0.0, |b| b.z * unroll);
        move |p: Point| {
            let r = (v.to_screen(Point::new(p.x, p.y + d)) - o) * ppp;
            (r.x, r.y)
        }
    };
    let style = Style { bg, travel: s.travel, shade: s.shade, dark };
    let begun = Instant::now();
    let Some(img) = &mut s.image else { return };
    let from = s.drawn;
    while s.drawn < h.index {
        draw(img, plan, s.drawn, 1.0, &at(s.drawn), &style);
        s.drawn += 1;
        if s.drawn.is_multiple_of(256) && begun.elapsed() > Duration::from_millis(12) {
            ui.ctx().request_repaint();
            break;
        }
    }
    // The unfinished move is drawn too and simply drawn over later.
    if s.drawn == h.index && h.index < plan.moves.len() && h.fraction > 0.0 {
        draw(img, plan, h.index, h.fraction, &at(h.index), &style);
    }
    if from != s.drawn || h.fraction > 0.0 || s.tex.is_none() || s.drawn == 0 {
        match &mut s.tex {
            Some(t) if t.resolution() == size => t.set(img.clone(), TextureOptions::NEAREST),
            t => *t = Some(ui.ctx().load_texture("preview", img.clone(), TextureOptions::NEAREST)),
        }
    }
}
fn save(a: &mut App, s: &PreviewState) {
    let Some(img) = &s.image else { return };
    let Some(path) = rfd::FileDialog::new().set_file_name("preview.png").add_filter("PNG", &["png"]).save_file() else { return };
    let data = img.pixels().iter().flat_map(|c| c.to_array()).collect();
    let r = taglio_camera::Rgba { width: img.resolution()[0] as u32, height: img.resolution()[1] as u32, data }
        .encode_png()
        .map_err(|e| e.to_string())
        .and_then(|b| std::fs::write(path, b).map_err(|e| e.to_string()));
    a.report(r);
}
