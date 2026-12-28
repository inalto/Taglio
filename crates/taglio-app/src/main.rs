use eframe::egui;
use egui_dock::{DockArea, DockState, NodeIndex, TabViewer};

struct Tabs;
impl TabViewer for Tabs {
    type Tab = String;
    fn id(&mut self, tab: &mut String) -> egui::Id {
        egui::Id::new(tab.as_str())
    }
    fn title(&mut self, tab: &mut String) -> egui::WidgetText {
        tab.as_str().into()
    }
    fn ui(&mut self, ui: &mut egui::Ui, tab: &mut String) {
        if tab == "Canvas" {
            let (r, p) = ui.allocate_painter(ui.available_size(), egui::Sense::click_and_drag());
            p.rect_filled(r.rect, 0.0, egui::Color32::WHITE);
        } else {
            ui.label(tab.as_str());
        }
    }
}
struct App {
    dock: DockState<String>,
    frames: u32,
}
impl eframe::App for App {
    fn ui(&mut self, ui: &mut egui::Ui, _f: &mut eframe::Frame) {
        DockArea::new(&mut self.dock).show_inside(ui, &mut Tabs);
        self.frames += 1;
        if std::env::args().any(|a| a == "--smoke") {
            if self.frames > 5 {
                println!("smoke ok");
                ui.ctx().send_viewport_cmd(egui::ViewportCommand::Close);
            }
            ui.ctx().request_repaint();
        }
    }
}
fn main() -> eframe::Result {
    let mut dock = DockState::new(vec!["Canvas".to_owned()]);
    dock.main_surface_mut().split_right(NodeIndex::root(), 0.75, vec!["Operations".to_owned()]);
    eframe::run_native("Taglio", eframe::NativeOptions::default(), Box::new(|_| Ok(Box::new(App { dock, frames: 0 }))))
}
