//! Lists characters used in the interface that the bundled fonts cannot draw.
use eframe::egui;
struct P;
impl eframe::App for P {
    fn ui(&mut self, ui: &mut egui::Ui, _: &mut eframe::Frame) {
        let c = ui.ctx().clone();
        let mut text = String::from("↗↖↙↘•−");
        for e in std::fs::read_dir("crates/taglio-app/src").unwrap() {
            text += &std::fs::read_to_string(e.unwrap().path()).unwrap();
        }
        let mut miss: Vec<char> =
            text.chars().filter(|x| !x.is_ascii() && !c.fonts_mut(|f| f.has_glyph(&egui::FontId::proportional(14.0), *x))).collect();
        miss.sort();
        miss.dedup();
        println!("missing: {miss:?}");
        c.send_viewport_cmd(egui::ViewportCommand::Close);
    }
}
fn main() -> eframe::Result {
    eframe::run_native("probe", eframe::NativeOptions { persist_window: false, ..Default::default() }, Box::new(|_| Ok(Box::new(P))))
}
