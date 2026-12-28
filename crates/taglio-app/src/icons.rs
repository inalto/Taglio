//! Original line icons on a 24-unit grid, drawn with the painter so they stay sharp at any scale.
use eframe::egui::{self, Color32, Pos2, Rect, Response, Sense, Stroke, Ui, vec2};

/// `M x y L x y ...` strokes and `C x y r` circles, separated by spaces.
fn data(name: &str) -> &'static str {
    match name {
        "select" => "M 6 3 L 6 19 L 10 15 L 13 21 L 16 19.5 L 13 14 L 19 14 L 6 3",
        "node" => "M 4 18 L 9 8 L 17 8 L 20 16 C 9 8 2.4 C 17 8 2.4",
        "line" => "M 4 19 L 10 7 L 14 15 L 20 5",
        "curve" => "M 3 18 L 5 10 L 8.5 6.5 L 12 9 L 14 14 L 17 17 L 21 13",
        "rect" => "M 4 6 L 20 6 L 20 18 L 4 18 L 4 6",
        "ellipse" => "C 12 12 8",
        "polygon" => "M 12 3 L 20.5 9.5 L 17.3 20 L 6.7 20 L 3.5 9.5 L 12 3",
        "text" => "M 5 6 L 5 4 L 19 4 L 19 6 M 12 4 L 12 20 M 9 20 L 15 20",
        "code" => {
            "M 4 4 L 10 4 L 10 10 L 4 10 L 4 4 M 14 4 L 20 4 L 20 10 L 14 10 L 14 4 M 4 14 L 10 14 L 10 20 L 4 20 L 4 14 M 14 14 L 17 14 L 17 17 M 20 14 L 20 20 L 14 20"
        }
        "measure" => "M 3 16 L 16 3 L 21 8 L 8 21 L 3 16 M 7 12 L 9 14 M 10 9 L 13 12 M 13 6 L 15 8",
        "tabs" => "M 3 12 L 8 12 M 16 12 L 21 12 M 8 8 L 8 16 M 16 8 L 16 16",
        "start" => "C 6 12 3 M 9 12 L 20 12 M 16 8 L 20 12 L 16 16",
        "trim" => "M 4 4 L 14 16 M 20 4 L 10 16 C 7.5 18.5 2.8 C 16.5 18.5 2.8",
        "extend" => "M 3 12 L 15 12 M 12 8 L 16 12 L 12 16 M 20 4 L 20 20",
        "fillet" => "M 4 20 L 4 12 L 5 8 L 8 5 L 12 4 L 20 4",
        "laser" => "M 9 3 L 15 3 L 15 9 L 12 13 L 9 9 L 9 3 M 12 13 L 12 20 M 6 20 L 9 17 M 18 20 L 15 17 M 4 21 L 20 21",
        "new" => "M 6 3 L 14 3 L 19 8 L 19 21 L 6 21 L 6 3 M 14 3 L 14 8 L 19 8",
        "open" => "M 3 19 L 3 5 L 9 5 L 11 7 L 19 7 L 19 10 M 3 19 L 6 10 L 22 10 L 19 19 L 3 19",
        "save" => "M 4 4 L 17 4 L 20 7 L 20 20 L 4 20 L 4 4 M 8 4 L 8 9 L 15 9 L 15 4 M 8 20 L 8 14 L 16 14 L 16 20",
        "import" => "M 12 3 L 12 14 M 8 10 L 12 14 L 16 10 M 4 15 L 4 20 L 20 20 L 20 15",
        "export" => "M 12 14 L 12 3 M 8 7 L 12 3 L 16 7 M 4 15 L 4 20 L 20 20 L 20 15",
        "undo" => "M 8 5 L 4 9 L 8 13 M 4 9 L 15 9 L 19 11 L 20 15 L 18 19 L 13 20",
        "redo" => "M 16 5 L 20 9 L 16 13 M 20 9 L 9 9 L 5 11 L 4 15 L 6 19 L 11 20",
        "zoom-page" => "M 4 4 L 20 4 L 20 20 L 4 20 L 4 4 M 8 8 L 16 8 L 16 16 L 8 16 L 8 8",
        "zoom-selection" => {
            "M 4 8 L 4 4 L 8 4 M 16 4 L 20 4 L 20 8 M 20 16 L 20 20 L 16 20 M 8 20 L 4 20 L 4 16 M 9 9 L 15 9 L 15 15 L 9 15 L 9 9"
        }
        "preview" => "M 7 4 L 19 12 L 7 20 L 7 4",
        "settings" => {
            "C 12 12 3.2 C 12 12 7 M 12 2 L 12 5 M 12 19 L 12 22 M 2 12 L 5 12 M 19 12 L 22 12 M 5 5 L 7 7 M 17 17 L 19 19 M 5 19 L 7 17 M 17 7 L 19 5"
        }
        "group" => "M 3 3 L 21 3 L 21 21 L 3 21 L 3 3 M 6 6 L 13 6 L 13 13 L 6 13 L 6 6 M 15 11 L 18 11 L 18 18 L 11 18 L 11 15",
        "ungroup" => "M 3 3 L 11 3 L 11 11 L 3 11 L 3 3 M 13 13 L 21 13 L 21 21 L 13 21 L 13 13",
        "align-left" => "M 4 3 L 4 21 M 7 6 L 19 6 L 19 10 L 7 10 L 7 6 M 7 14 L 14 14 L 14 18 L 7 18 L 7 14",
        "align-right" => "M 20 3 L 20 21 M 17 6 L 5 6 L 5 10 L 17 10 L 17 6 M 17 14 L 10 14 L 10 18 L 17 18 L 17 14",
        "align-top" => "M 3 4 L 21 4 M 6 7 L 6 19 L 10 19 L 10 7 L 6 7 M 14 7 L 14 14 L 18 14 L 18 7 L 14 7",
        "align-bottom" => "M 3 20 L 21 20 M 6 17 L 6 5 L 10 5 L 10 17 L 6 17 M 14 17 L 14 10 L 18 10 L 18 17 L 14 17",
        "align-h" => "M 12 2 L 12 22 M 5 6 L 19 6 L 19 10 L 5 10 L 5 6 M 8 14 L 16 14 L 16 18 L 8 18 L 8 14",
        "align-v" => "M 2 12 L 22 12 M 6 5 L 6 19 L 10 19 L 10 5 L 6 5 M 14 8 L 14 16 L 18 16 L 18 8 L 14 8",
        "union" => "M 4 4 L 14 4 L 14 10 L 20 10 L 20 20 L 10 20 L 10 14 L 4 14 L 4 4",
        "subtract" => "M 4 4 L 14 4 L 14 10 L 10 10 L 10 14 L 4 14 L 4 4 M 17 17 L 21 17",
        "intersect" => "M 10 10 L 14 10 L 14 14 L 10 14 L 10 10 M 4 4 L 7 4 M 4 4 L 4 7 M 20 20 L 17 20 M 20 20 L 20 17",
        "offset" => "M 8 8 L 16 8 L 16 16 L 8 16 L 8 8 M 3 3 L 21 3 L 21 21 L 3 21 L 3 3",
        "array" => {
            "M 4 4 L 9 4 L 9 9 L 4 9 L 4 4 M 15 4 L 20 4 L 20 9 L 15 9 L 15 4 M 4 15 L 9 15 L 9 20 L 4 20 L 4 15 M 15 15 L 20 15 L 20 20 L 15 20 L 15 15"
        }
        "eye" => "M 2 12 L 6 7 L 12 5 L 18 7 L 22 12 L 18 17 L 12 19 L 6 17 L 2 12 C 12 12 3",
        "output" => "M 4 12 L 9 18 L 20 5",
        "up" => "M 5 15 L 12 8 L 19 15",
        "down" => "M 5 9 L 12 16 L 19 9",
        "left" => "M 15 5 L 8 12 L 15 19",
        "right" => "M 9 5 L 16 12 L 9 19",
        "to-start" => "M 6 5 L 6 19 M 18 5 L 9 12 L 18 19",
        "to-next" => "M 6 5 L 15 12 L 6 19 M 18 5 L 18 19",
        "home" => "M 3 12 L 12 4 L 21 12 M 6 10 L 6 20 L 18 20 L 18 10",
        "play" => "M 7 4 L 19 12 L 7 20 L 7 4",
        "pause" => "M 8 5 L 8 19 M 16 5 L 16 19",
        "stop" => "M 6 6 L 18 6 L 18 18 L 6 18 L 6 6",
        "frame" => {
            "M 4 8 L 4 4 L 8 4 M 11 4 L 13 4 M 16 4 L 20 4 L 20 8 M 20 11 L 20 13 M 20 16 L 20 20 L 16 20 M 13 20 L 11 20 M 8 20 L 4 20 L 4 16 M 4 13 L 4 11"
        }
        "plus" => "M 12 5 L 12 19 M 5 12 L 19 12",
        "trash" => "M 4 6 L 20 6 M 9 6 L 9 3 L 15 3 L 15 6 M 6 6 L 7 21 L 17 21 L 18 6",
        "lock" => "M 6 11 L 18 11 L 18 20 L 6 20 L 6 11 M 8 11 L 8 7 L 10 4 L 14 4 L 16 7 L 16 11",
        "flip-h" => "M 12 3 L 12 21 M 9 7 L 3 17 L 9 17 L 9 7 M 15 7 L 21 17 L 15 17 L 15 7",
        "flip-v" => "M 3 12 L 21 12 M 7 9 L 17 3 L 17 9 L 7 9 M 7 15 L 17 21 L 17 15 L 7 15",
        "rotate" => "M 19 12 L 18 16 L 14 19 L 9 19 L 5 15 L 5 10 L 8 6 L 13 5 L 17 7 M 17 3 L 17 7 L 13 7.5",
        "guide" => "M 8 2 L 8 22 M 2 8 L 22 8",
        "center" => "C 12 12 8 M 12 8 L 12 16 M 8 12 L 16 12",
        "mirror" => "M 4 20 L 20 4 M 5 5 L 11 5 L 5 11 L 5 5 M 19 19 L 13 19 L 19 13 L 19 19",
        _ => "C 12 12 2",
    }
}
pub fn paint(p: &egui::Painter, name: &str, rect: Rect, color: Color32) {
    let s = rect.width() / 24.0;
    let st = Stroke::new((1.6 * s).max(1.0), color);
    let mut it = data(name).split(' ');
    let mut line: Vec<Pos2> = vec![];
    let flush = |l: &mut Vec<Pos2>| {
        if l.len() > 1 {
            p.add(egui::Shape::line(std::mem::take(l), st));
        }
        l.clear();
    };
    while let Some(c) = it.next() {
        let mut n = || it.next().and_then(|v| v.parse::<f32>().ok()).unwrap_or(0.0);
        let q = rect.min + vec2(n(), n()) * s;
        match c {
            "M" => {
                flush(&mut line);
                line.push(q);
            }
            "C" => {
                let r = n() * s;
                p.circle_stroke(q, r, st);
            }
            _ => line.push(q),
        }
    }
    flush(&mut line);
}
/// Icon button with an accessible name; the tooltip repeats it.
pub fn button(ui: &mut Ui, name: &str, label: &str, on: bool, enabled: bool) -> Response {
    let size = ui.spacing().interact_size.y + 4.0;
    let (rect, r) = ui.allocate_exact_size(vec2(size, size), if enabled { Sense::click() } else { Sense::hover() });
    r.widget_info(|| egui::WidgetInfo::selected(egui::accesskit::Role::Button, enabled, on, label));
    if ui.is_rect_visible(rect) {
        let v = if enabled { ui.style().interact_selectable(&r, on) } else { ui.visuals().widgets.noninteractive };
        if on || (enabled && (r.hovered() || r.has_focus())) {
            ui.painter().rect_filled(rect, 4.0, v.bg_fill);
        }
        if r.has_focus() {
            ui.painter().rect_stroke(rect, 4.0, Stroke::new(1.5, crate::theme::EMBER), egui::StrokeKind::Inside);
        }
        let c = if enabled { v.fg_stroke.color } else { v.fg_stroke.color.gamma_multiply(0.35) };
        paint(ui.painter(), name, rect.shrink(4.5), c);
    }
    r
}
/// The program icon: a glowing cut through a dark sheet. Drawn here, so there is no picture file to keep in step.
pub fn app_icon(n: u32) -> Vec<u8> {
    let s = 4;
    let shade = |x: f32, y: f32| -> [f32; 4] {
        // Rounded square.
        let (dx, dy) = ((x - 0.5).abs() - 0.28, (y - 0.5).abs() - 0.28);
        let d = dx.max(0.0).hypot(dy.max(0.0)) + dx.max(dy).min(0.0) - 0.18;
        if d > 0.0 {
            return [0.0; 4];
        }
        let base = [0.10 + 0.05 * (1.0 - y), 0.11 + 0.05 * (1.0 - y), 0.14 + 0.06 * (1.0 - y)];
        // The letter T, whose stem is the beam.
        let bar = (x - 0.5).abs() < 0.26 && (y - 0.29).abs() < 0.045;
        let beam = (x - 0.5).abs() < 0.03 + 0.012 * (0.8 - y) && y > 0.29 && y < 0.74;
        let glow = (1.0 - ((x - 0.5) / 0.22).hypot((y - 0.76) / 0.13)).clamp(0.0, 1.0).powi(2);
        let c = if bar {
            [0.93, 0.94, 0.96]
        } else if beam {
            [1.0, 0.45, 0.16]
        } else {
            [base[0] + (1.0 - base[0]) * glow, base[1] + (0.50 - base[1]) * glow, base[2] + (0.14 - base[2]) * glow]
        };
        [c[0], c[1], c[2], 1.0]
    };
    let mut out = Vec::with_capacity((n * n * 4) as usize);
    for y in 0..n {
        for x in 0..n {
            let mut t = [0.0f32; 4];
            for i in 0..s * s {
                let p = shade(
                    (x as f32 + ((i % s) as f32 + 0.5) / s as f32) / n as f32,
                    (y as f32 + ((i / s) as f32 + 0.5) / s as f32) / n as f32,
                );
                for k in 0..3 {
                    t[k] += p[k] * p[3];
                }
                t[3] += p[3];
            }
            let a = t[3].max(1e-6);
            out.extend([t[0] / a, t[1] / a, t[2] / a, t[3] / (s * s) as f32].map(|v| (v * 255.0).round() as u8));
        }
    }
    out
}
pub fn window_icon() -> egui::IconData {
    egui::IconData { rgba: app_icon(128), width: 128, height: 128 }
}
