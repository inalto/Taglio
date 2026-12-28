//! Taglio's look: graphite surfaces, paper canvas and an ember accent.
use eframe::egui::{self, Color32, CornerRadius, Stroke};

pub const EMBER: Color32 = Color32::from_rgb(236, 98, 40);
pub const SAFE: Color32 = Color32::from_rgb(56, 158, 96);
pub const WARN: Color32 = Color32::from_rgb(214, 148, 24);
pub const DANGER: Color32 = Color32::from_rgb(206, 52, 44);
pub const SIM: Color32 = Color32::from_rgb(126, 84, 214);

pub struct CanvasColors {
    pub outside: Color32,
    pub page: Color32,
    pub grid: Color32,
    pub grid_major: Color32,
    pub border: Color32,
    pub select: Color32,
    pub guide: Color32,
}
pub fn canvas(dark: bool) -> CanvasColors {
    if dark {
        CanvasColors {
            outside: Color32::from_rgb(24, 26, 29),
            page: Color32::from_rgb(38, 41, 45),
            grid: Color32::from_rgb(48, 52, 57),
            grid_major: Color32::from_rgb(62, 67, 73),
            border: Color32::from_rgb(120, 126, 134),
            select: EMBER,
            guide: Color32::from_rgb(0, 160, 170),
        }
    } else {
        CanvasColors {
            outside: Color32::from_rgb(222, 220, 214),
            page: Color32::from_rgb(252, 251, 247),
            grid: Color32::from_rgb(236, 233, 225),
            grid_major: Color32::from_rgb(216, 212, 201),
            border: Color32::from_rgb(120, 116, 106),
            select: EMBER,
            guide: Color32::from_rgb(0, 140, 150),
        }
    }
}
pub fn apply(ctx: &egui::Context, dark: bool, high_contrast: bool, scale: f32) {
    let mut v = if dark { egui::Visuals::dark() } else { egui::Visuals::light() };
    v.selection.bg_fill = EMBER.gamma_multiply(if dark { 0.55 } else { 0.35 });
    v.selection.stroke = Stroke::new(1.0, if dark { Color32::WHITE } else { Color32::from_rgb(90, 30, 6) });
    v.hyperlink_color = EMBER;
    let r = CornerRadius::same(4);
    for w in [&mut v.widgets.noninteractive, &mut v.widgets.inactive, &mut v.widgets.hovered, &mut v.widgets.active, &mut v.widgets.open] {
        w.corner_radius = r;
    }
    v.window_corner_radius = CornerRadius::same(8);
    if dark {
        v.panel_fill = Color32::from_rgb(31, 34, 38);
        v.window_fill = Color32::from_rgb(36, 39, 44);
        v.extreme_bg_color = Color32::from_rgb(20, 22, 25);
    } else {
        v.panel_fill = Color32::from_rgb(244, 242, 237);
        v.window_fill = Color32::from_rgb(249, 248, 244);
    }
    if high_contrast {
        v.panel_fill = Color32::BLACK;
        v.window_fill = Color32::BLACK;
        v.extreme_bg_color = Color32::BLACK;
        v.override_text_color = Some(Color32::WHITE);
        for w in [&mut v.widgets.inactive, &mut v.widgets.hovered, &mut v.widgets.active, &mut v.widgets.open] {
            w.bg_stroke = Stroke::new(1.0, Color32::WHITE);
        }
    }
    ctx.set_visuals(v);
    ctx.all_styles_mut(|s| {
        s.spacing.item_spacing = egui::vec2(6.0, 5.0);
        s.spacing.button_padding = egui::vec2(7.0, 3.0);
        s.spacing.interact_size.y = 22.0;
    });
    ctx.set_zoom_factor(scale.clamp(0.6, 3.0));
}
/// Arrows and signs that the proportional font lacks come from the fixed-width one.
pub fn fonts(ctx: &egui::Context) {
    let mut f = egui::FontDefinitions::default();
    let mono = f.families.get(&egui::FontFamily::Monospace).cloned().unwrap_or_default();
    let list = f.families.entry(egui::FontFamily::Proportional).or_default();
    for m in mono {
        if !list.contains(&m) {
            list.push(m);
        }
    }
    ctx.set_fonts(f);
}
pub fn rgb(c: [u8; 3]) -> Color32 {
    Color32::from_rgb(c[0], c[1], c[2])
}
/// Operation colours must stay visible on the current page colour.
pub fn on_page(c: [u8; 3], dark: bool) -> Color32 {
    let lum = 0.3 * c[0] as f32 + 0.59 * c[1] as f32 + 0.11 * c[2] as f32;
    if dark && lum < 90.0 {
        let f = |v: u8| (v as f32 * 0.5 + 118.0) as u8;
        Color32::from_rgb(f(c[0]), f(c[1]), f(c[2]))
    } else {
        rgb(c)
    }
}
