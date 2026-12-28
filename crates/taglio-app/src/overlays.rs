//! Things drawn on the canvas that are not artwork: camera image, plan, origin, laser position.
use crate::app::App;
use crate::theme;
use eframe::egui::{self, Color32, Shape, Stroke, pos2, vec2};
use taglio_document::plan::MoveKind;
use taglio_document::{JobSettings, StartMode};

pub fn below(app: &App, p: &egui::Painter) {
    if let Some((tex, area, opacity)) = app.camera.overlay() {
        let r = app.view.rect_to_screen(area);
        p.image(tex, r, egui::Rect::from_min_max(pos2(0.0, 0.0), pos2(1.0, 1.0)), Color32::WHITE.gamma_multiply(opacity));
    }
}
pub fn above(app: &App, p: &egui::Painter) {
    let v = &app.view;
    let dark = p.ctx().global_style().visuals.dark_mode;
    let proj = app.editor.project();
    if app.show_travel
        && let Some(plan) = &app.plan
    {
        // Machine space back to design space.
        let inv = plan.placement.inverse();
        let c = if app.plan_is_current() { theme::DANGER } else { theme::DANGER.gamma_multiply(0.35) };
        let mut lines = vec![];
        for (i, m) in plan.moves.iter().enumerate().filter(|(_, m)| matches!(m.kind, MoveKind::Rapid)).take(20_000) {
            lines.extend(Shape::dashed_line(&[v.to_screen(inv * plan.from(i)), v.to_screen(inv * m.to)], Stroke::new(1.0, c), 4.0, 4.0));
        }
        p.extend(lines);
    }
    // Job origin of relative jobs.
    let JobSettings { start, origin, selection_only, selection_origin } = proj.job.clone();
    if start != StartMode::Absolute {
        let ids: Vec<_> = if selection_only && selection_origin {
            app.editor.selection().iter().copied().collect()
        } else {
            proj.shapes.iter().map(|s| s.id).collect()
        };
        if let Some(b) = app.scene.bounds(ids) {
            let q = v.to_screen(origin.of(b));
            p.rect_filled(egui::Rect::from_center_size(q, vec2(9.0, 9.0)), 1.0, theme::SAFE);
            p.rect_stroke(egui::Rect::from_center_size(q, vec2(14.0, 14.0)), 1.0, Stroke::new(1.0, theme::SAFE), egui::StrokeKind::Middle);
        }
    }
    for (i, t) in proj.print_and_cut.design_targets.iter().enumerate() {
        if let Some(t) = t {
            let q = v.to_screen(*t);
            p.circle_stroke(q, 8.0, Stroke::new(2.0, theme::canvas(dark).guide));
            p.line_segment([q - vec2(12.0, 0.0), q + vec2(12.0, 0.0)], Stroke::new(1.0, theme::canvas(dark).guide));
            p.line_segment([q - vec2(0.0, 12.0), q + vec2(0.0, 12.0)], Stroke::new(1.0, theme::canvas(dark).guide));
            p.text(
                q + vec2(10.0, -10.0),
                egui::Align2::LEFT_BOTTOM,
                format!("{}", i + 1),
                egui::FontId::proportional(12.0),
                theme::canvas(dark).guide,
            );
        }
    }
    if let Some((m, fresh)) = app.machine.position_xy() {
        let q = v.to_screen(app.device().to_machine().inverse() * m);
        let c = if app.machine.is_simulator() { theme::SIM } else { theme::DANGER };
        let c = if fresh { c } else { c.gamma_multiply(0.4) };
        p.circle_stroke(q, 5.0, Stroke::new(2.0, c));
        p.line_segment([q - vec2(10.0, 0.0), q + vec2(10.0, 0.0)], Stroke::new(1.0, c));
        p.line_segment([q - vec2(0.0, 10.0), q + vec2(0.0, 10.0)], Stroke::new(1.0, c));
    }
    if app.machine.is_simulator() {
        let r = p.text(
            v.rect.center_top() + vec2(0.0, 26.0),
            egui::Align2::CENTER_TOP,
            taglio_device::SIMULATOR_LABEL,
            egui::FontId::proportional(15.0),
            theme::SIM,
        );
        p.rect_stroke(r.expand(4.0), 4.0, Stroke::new(1.5, theme::SIM), egui::StrokeKind::Outside);
    }
}
