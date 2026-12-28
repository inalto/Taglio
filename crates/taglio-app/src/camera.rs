//! Camera panel: live picture, lens calibration, alignment with the workspace, overlay and head
//! camera. Pictures come from a worker thread; long calculations run as jobs.
use crate::app::{App, Level};
use crate::field::Num;
use crate::i18n::tr;
use crate::theme;
use eframe::egui::{self, Color32, ColorImage, TextureHandle, TextureId, TextureOptions, Ui, pos2, vec2};
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{Receiver, sync_channel};
use std::time::Duration;
use taglio_camera::source::pattern_scene;
use taglio_camera::*;
use taglio_document::geometry::{Point, Rect};
use taglio_document::{BitmapShape, Dither, ImageSettings, Resource, Shape, ShapeKind};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
enum Source {
    #[default]
    System,
    Http,
    File,
    Simulator,
}
struct Live {
    rx: Receiver<Result<Frame>>,
    stop: Arc<AtomicBool>,
    id: String,
}
impl Drop for Live {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
    }
}
#[derive(Default)]
enum Click {
    #[default]
    None,
    /// Clicking markers for the alignment, one after the other.
    Markers(Vec<Point>),
    Head,
}
pub struct CameraPanel {
    source: Source,
    url: String,
    found: Vec<CameraInfo>,
    chosen: String,
    live: Option<Live>,
    frame: Option<Frame>,
    tex: Option<TextureHandle>,
    error: Option<String>,
    spec: PatternSpec,
    fisheye: bool,
    views: Vec<View>,
    cal: Option<Calibration>,
    align: Option<Alignment>,
    layout: MarkerLayout,
    turns: u8,
    click: Click,
    height: f64,
    overlay: Option<(TextureHandle, Rect)>,
    capture: Option<Rgba>,
    pub show: bool,
    opacity: f32,
    head: Option<HeadAlignment>,
    seen: Vec<HeadObservation>,
    marker: (f64, f64),
    tiles: Vec<Tile>,
}
impl Default for CameraPanel {
    fn default() -> Self {
        Self {
            source: Source::System,
            url: "http://".into(),
            found: vec![],
            chosen: String::new(),
            live: None,
            frame: None,
            tex: None,
            error: None,
            spec: PatternSpec::default(),
            fisheye: false,
            views: vec![],
            cal: None,
            align: None,
            layout: MarkerLayout { points: vec![], size: 10.0 },
            turns: 0,
            click: Click::None,
            height: 0.0,
            overlay: None,
            capture: None,
            show: true,
            opacity: 0.7,
            head: None,
            seen: vec![],
            marker: (0.0, 0.0),
            tiles: vec![],
        }
    }
}
impl CameraPanel {
    pub fn overlay(&self) -> Option<(TextureId, Rect, f32)> {
        self.overlay.as_ref().filter(|_| self.show).map(|(t, r)| (t.id(), *r, self.opacity))
    }
    fn id(&self) -> String {
        self.live.as_ref().map_or(self.chosen.clone(), |l| l.id.clone())
    }
}
fn folder(a: &App, id: &str) -> PathBuf {
    let key = &taglio_document::content_hash(&id)[..24];
    a.dirs.data.join("cameras").join(key)
}
fn store(a: &mut App, name: &str, json: Result<String>) {
    let dir = folder(a, &a.camera.id());
    let r = json.map_err(|e| e.to_string()).and_then(|j| {
        std::fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
        taglio_library::store::write_atomic(&dir.join(name), j.as_bytes(), taglio_library::store::Previous::Keep).map_err(|e| e.to_string())
    });
    a.report(r);
}
fn load_stored(a: &mut App) {
    let dir = folder(a, &a.camera.id());
    let read = |n: &str| std::fs::read_to_string(dir.join(n)).ok();
    a.camera.cal = read("lens.json").and_then(|t| Calibration::from_json(&t).ok());
    a.camera.align = read("alignment.json").and_then(|t| Alignment::from_json(&t).ok());
    a.camera.head = read("head.json").and_then(|t| HeadAlignment::from_json(&t).ok());
}
fn make(source: Source, url: &str, file: &str, spec: &PatternSpec) -> Result<Box<dyn CameraSource>> {
    Ok(match source {
        Source::System => Box::new(ExternalCamera::system(None, false)?),
        Source::Http => Box::new(HttpCamera::new(url)?),
        Source::File => Box::new(FileCamera::new(file)),
        Source::Simulator => {
            let lens = Intrinsics::ideal(960, 720, 800.0);
            let c = spec.bounds().center();
            Box::new(SyntheticCamera::new(
                "SIMULATOR camera",
                960,
                720,
                lens,
                Pose::looking_at(c, 420.0, 0.15, -0.1, 0.05),
                pattern_scene(*spec, Point::ZERO),
            )?)
        }
    })
}
fn start(a: &mut App) {
    let c = &a.camera;
    let (source, url, id, spec, ctx) = (c.source, c.url.clone(), c.chosen.clone(), c.spec, a.ctx.clone());
    let stop = Arc::new(AtomicBool::new(false));
    let (tx, rx) = sync_channel(1);
    let halt = stop.clone();
    let wanted = id.clone();
    std::thread::spawn(move || {
        let file = wanted.strip_prefix("file:").unwrap_or(&wanted).to_owned();
        let mut cam = match make(source, &url, &file, &spec).and_then(|mut c| c.open(&wanted).map(|_| c)) {
            Ok(c) => c,
            Err(e) => {
                let _ = tx.send(Err(e));
                return ctx.request_repaint();
            }
        };
        while !halt.load(Ordering::Relaxed) {
            let f = cam.grab();
            let bad = f.is_err();
            if tx.send(f).is_err() || bad {
                break;
            }
            ctx.request_repaint();
            std::thread::sleep(Duration::from_millis(80));
        }
        cam.close();
        ctx.request_repaint();
    });
    a.camera.error = None;
    a.camera.live = Some(Live { rx, stop, id });
    load_stored(a);
}
fn list(a: &mut App) {
    let c = &a.camera;
    let (source, url, file, spec) = (c.source, c.url.clone(), c.chosen.strip_prefix("file:").unwrap_or(&c.chosen).to_owned(), c.spec);
    a.spawn(&tr("job-cameras", "Looking for cameras"), "camera", move |_| {
        let r = make(source, &url, &file, &spec).and_then(|mut c| c.list());
        Box::new(move |a| match r {
            Ok(v) => {
                a.camera.chosen = v.first().map(|c| c.id.clone()).unwrap_or_default();
                if v.is_empty() {
                    a.info(tr("camera-none", "No camera was found"));
                }
                a.camera.found = v;
            }
            Err(e) => a.error(e.to_string()),
        })
    });
}
fn poll(a: &mut App) {
    let last = a.camera.live.as_ref().and_then(|l| l.rx.try_iter().last());
    match last {
        Some(Ok(f)) => {
            let img = ColorImage::from_rgb([f.width as usize, f.height as usize], &f.rgb);
            match &mut a.camera.tex {
                Some(t) => t.set(img, TextureOptions::LINEAR),
                t => *t = Some(a.ctx.load_texture("camera", img, TextureOptions::LINEAR)),
            }
            a.camera.frame = Some(f);
        }
        Some(Err(e)) => {
            a.camera.error = Some(crate::messages::localize(&e.to_string()));
            a.camera.live = None;
        }
        None => {}
    }
}
fn today(a: &App) -> String {
    a.now().chars().take(10).collect()
}
pub fn panel(a: &mut App, ui: &mut Ui) {
    poll(a);
    egui::ScrollArea::vertical().auto_shrink([false, false]).show(ui, |ui| {
        source(a, ui);
        let clicked = picture(a, ui);
        overlay_section(a, ui);
        egui::CollapsingHeader::new(tr("camera-lens", "1. Lens calibration")).show(ui, |ui| lens(a, ui));
        egui::CollapsingHeader::new(tr("camera-align", "2. Alignment with the workspace")).show(ui, |ui| alignment(a, ui, clicked));
        egui::CollapsingHeader::new(tr("camera-head", "Camera on the laser head")).show(ui, |ui| head(a, ui, clicked));
    });
}
fn source(a: &mut App, ui: &mut Ui) {
    let name = |s: Source| match s {
        Source::System => tr("camera-system", "Camera of this computer"),
        Source::Http => tr("camera-http", "Network camera"),
        Source::File => tr("camera-file", "Picture file or folder"),
        Source::Simulator => "SIMULATOR".into(),
    };
    let on = a.camera.live.is_some();
    ui.add_enabled_ui(!on, |ui| {
        let before = a.camera.source;
        egui::ComboBox::from_id_salt("cam-source").selected_text(name(a.camera.source)).show_ui(ui, |ui| {
            for s in [Source::System, Source::Http, Source::File, Source::Simulator] {
                ui.selectable_value(&mut a.camera.source, s, name(s));
            }
        });
        if before != a.camera.source {
            a.camera.found.clear();
            a.camera.chosen.clear();
        }
        match a.camera.source {
            Source::System => {
                ui.weak(tr("camera-ffmpeg", "Uses the program ffmpeg, which must be installed on this computer."));
            }
            Source::Http => {
                ui.text_edit_singleline(&mut a.camera.url);
            }
            Source::File => {
                if ui.button(tr("choose-file", "Choose file…")).clicked()
                    && let Some(p) = rfd::FileDialog::new().add_filter(tr("images", "Images"), &["png", "jpg", "jpeg", "bmp"]).pick_file()
                {
                    a.camera.chosen = format!("file:{}", p.display());
                    list(a);
                }
            }
            Source::Simulator => {}
        }
        if a.camera.source != Source::File
            && ui.add_enabled(!a.busy("camera"), egui::Button::new(tr("camera-find", "Find cameras"))).clicked()
        {
            list(a);
        }
        for c in a.camera.found.clone() {
            ui.radio_value(&mut a.camera.chosen, c.id, c.name);
        }
    });
    ui.horizontal(|ui| {
        if on {
            if ui.button(tr("camera-stop", "Stop camera")).clicked() {
                a.camera.live = None;
            }
        } else if ui
            .add_enabled(!a.camera.chosen.is_empty(), egui::Button::new(tr("camera-start", "Start camera")))
            .on_disabled_hover_text(tr("camera-choose", "Find and choose a camera first"))
            .clicked()
        {
            start(a);
        }
        if a.camera.source == Source::Simulator {
            ui.colored_label(theme::SIM, "SIMULATOR");
        }
    });
    if let Some(e) = &a.camera.error {
        ui.colored_label(theme::DANGER, e);
    }
}
/// The live picture. Returns the camera pixel that was clicked.
fn picture(a: &mut App, ui: &mut Ui) -> Option<Point> {
    let (t, f) = (a.camera.tex.as_ref()?, a.camera.frame.as_ref()?);
    let w = ui.available_width().min(560.0);
    let k = w / f.width as f32;
    let (r, p) = ui.allocate_painter(vec2(w, f.height as f32 * k), egui::Sense::click());
    p.image(t.id(), r.rect, egui::Rect::from_min_max(pos2(0.0, 0.0), pos2(1.0, 1.0)), Color32::WHITE);
    let dot = |q: Point, c: Color32| {
        p.circle_stroke(r.rect.min + vec2(q.x as f32 * k, q.y as f32 * k), 4.0, egui::Stroke::new(2.0, c));
    };
    if let Click::Markers(v) = &a.camera.click {
        v.iter().for_each(|q| dot(*q, theme::EMBER));
    }
    if let Some(v) = a.camera.views.last() {
        v.image.iter().for_each(|q| dot(*q, theme::SAFE.gamma_multiply(0.5)));
    }
    r.clicked()
        .then(|| r.interact_pointer_pos())
        .flatten()
        .map(|q| Point::new(f64::from((q.x - r.rect.min.x) / k), f64::from((q.y - r.rect.min.y) / k)))
}
fn overlay_section(a: &mut App, ui: &mut Ui) {
    let ready = a.camera.cal.is_some() && a.camera.align.is_some() && a.camera.frame.is_some();
    ui.horizontal_wrapped(|ui| {
        if ui
            .add_enabled(ready && !a.busy("overlay"), egui::Button::new(tr("camera-overlay", "Show on workspace")))
            .on_disabled_hover_text(tr("camera-overlay-why", "Needs a running camera with calibration and alignment"))
            .clicked()
        {
            take_overlay(a);
        }
        ui.checkbox(&mut a.camera.show, tr("visible", "Visible"));
        ui.add(egui::Slider::new(&mut a.camera.opacity, 0.05..=1.0).text(tr("opacity", "Opacity")));
    });
    ui.horizontal(|ui| {
        ui.label(tr("material-height", "Material height"));
        Num::new(&mut a.camera.height).range(-500.0, 500.0).suffix("mm").named("camera height").show(ui);
        if ui
            .add_enabled(a.camera.capture.is_some(), egui::Button::new(tr("camera-to-image", "Add picture to design")))
            .on_hover_text(tr("camera-to-image-hint", "Then use Tools > Trace image to get outlines"))
            .clicked()
        {
            add_capture(a);
        }
    });
    if let (Some(c), Some(f)) = (&a.camera.cal, &a.camera.frame) {
        let v = c.check(&a.camera.id(), f.size(), &today(a), Some(365));
        if v != Validity::Valid {
            ui.colored_label(theme::WARN, format!("{}: {v:?}", tr("camera-cal-check", "Check the calibration")));
        }
    }
}
fn show_overlay(a: &mut App, img: Rgba, area: Rect) {
    let c = ColorImage::from_rgba_unmultiplied([img.width as usize, img.height as usize], &img.data);
    a.camera.overlay = Some((a.ctx.load_texture("overlay", c, TextureOptions::LINEAR), area));
    a.camera.capture = Some(img);
    a.camera.show = true;
}
fn take_overlay(a: &mut App) {
    let (Some(f), Some(c), Some(al)) = (a.camera.frame.clone(), a.camera.cal.clone(), a.camera.align.clone()) else { return };
    let (area, h) = (a.editor.project().workspace_rect(), a.camera.height);
    let ppm = (3000.0 / area.width().max(area.height())).min(8.0);
    a.spawn(&tr("job-overlay", "Straightening picture"), "overlay", move |_| {
        let r = if h == 0.0 { Ok(al) } else { al.at_height(h) }.and_then(|al| rectify(&f, &c, &al, area, ppm));
        Box::new(move |a| {
            if let Some(i) = a.report(r) {
                show_overlay(a, i, area)
            }
        })
    });
}
fn add_capture(a: &mut App) {
    let (Some(img), Some((_, area))) = (a.camera.capture.clone(), a.camera.overlay.clone()) else { return };
    let Some(png) = a.report(img.encode_png()) else { return };
    let mut id = None;
    a.edit("Camera picture", |p, _| {
        id = Some(p.add_resource(Resource::new("camera.png", None, png)));
        Ok(())
    });
    if let Some(image) = id {
        let s = ImageSettings { dither: Dither::Threshold, ..Default::default() };
        a.add_shape(
            Shape::new(
                ShapeKind::Bitmap(BitmapShape { image, width: area.width(), height: area.height(), settings: s, mask: None, crop: None }),
                None,
            )
            .at(area.center().x, area.center().y),
        );
    }
}
fn lens(a: &mut App, ui: &mut Ui) {
    ui.label(tr(
        "camera-lens-text",
        "Print the pattern, glue it to something flat and take at least five pictures: flat, tilted to each side and near the corners.",
    ));
    ui.horizontal_wrapped(|ui| {
        egui::ComboBox::from_id_salt("pattern").selected_text(format!("{:?}", a.camera.spec.kind)).show_ui(ui, |ui| {
            for k in [PatternKind::Chessboard, PatternKind::CircleGrid] {
                ui.selectable_value(&mut a.camera.spec.kind, k, format!("{k:?}"));
            }
        });
        for (l, v) in [(tr("columns", "Columns"), &mut a.camera.spec.cols), (tr("rows", "Rows"), &mut a.camera.spec.rows)] {
            ui.label(l);
            ui.add(egui::DragValue::new(v).range(3..=30));
        }
        ui.label(tr("pitch", "Distance"));
        Num::new(&mut a.camera.spec.pitch).range(1.0, 200.0).suffix("mm").named("pitch").show(ui);
        ui.checkbox(&mut a.camera.fisheye, tr("fisheye", "Very wide lens"));
    });
    ui.horizontal_wrapped(|ui| {
        if ui.button(tr("camera-pattern", "Add pattern to design")).clicked()
            && let Some(p) = a.report(a.camera.spec.artwork())
        {
            let c = a.editor.project().workspace_rect().center() - a.camera.spec.bounds().center();
            a.add_shape(Shape::path(p, None).at(c.x, c.y));
        }
        let live = a.camera.frame.is_some();
        if ui.add_enabled(live && !a.busy("lens"), egui::Button::new(tr("camera-take", "Take picture"))).clicked()
            && let Some(f) = a.camera.frame.clone()
        {
            let (spec, n) = (a.camera.spec, a.camera.views.len() + 1);
            a.spawn(&tr("job-pattern", "Looking for the pattern"), "lens", move |_| {
                let r = View::detect(format!("{n}"), &f, &spec);
                Box::new(move |a| {
                    if let Some(v) = a.report(r) {
                        a.camera.views.push(v)
                    }
                })
            });
        }
        if ui.add_enabled(!a.camera.views.is_empty(), egui::Button::new(tr("clear", "Clear"))).clicked() {
            a.camera.views.clear();
        }
        ui.label(format!("{} {}", a.camera.views.len(), tr("pictures", "pictures")));
        let size = a.camera.frame.as_ref().map(Frame::size);
        if ui.add_enabled(a.camera.views.len() >= 3 && size.is_some(), egui::Button::new(tr("camera-solve", "Calculate"))).clicked()
            && let Some((w, h)) = size
        {
            let (id, now, v) = (a.camera.id(), a.now(), a.camera.views.clone());
            let o = CalibrationOptions {
                model: if a.camera.fisheye { LensModel::Fisheye } else { LensModel::Standard },
                disc_radius: a.camera.spec.disc_radius(),
                ..Default::default()
            };
            a.spawn(&tr("job-lens", "Calculating the lens"), "lens", move |_| {
                let r = calibrate(&id, w, h, &now, &v, &o);
                Box::new(move |a| {
                    if let Some(c) = a.report(r) {
                        store(a, "lens.json", c.to_json());
                        // The old alignment was made with the old lens.
                        a.camera.align = None;
                        a.camera.cal = Some(c);
                    }
                })
            });
        }
    });
    if let Some(c) = &a.camera.cal {
        ui.colored_label(
            theme::SAFE,
            format!("{} {:.2} px ({})", tr("camera-error", "Average error"), c.rms_px, c.created.chars().take(10).collect::<String>()),
        );
        c.warnings.iter().for_each(|w| {
            ui.colored_label(theme::WARN, w);
        });
    }
}
fn alignment(a: &mut App, ui: &mut Ui, clicked: Option<Point>) {
    if a.camera.cal.is_none() {
        ui.weak(tr("camera-align-first", "Calibrate the lens first."));
        return;
    }
    ui.label(tr(
        "camera-align-text",
        "Mark the four crosses with low power on scrap material, do not move it, move the head away, then find them in the picture.",
    ));
    if a.camera.layout.points.is_empty() {
        let r = a.editor.project().workspace_rect();
        let r = r.inflate(-r.width() * 0.15, -r.height() * 0.15);
        if let Ok(l) = MarkerLayout::grid(r, 2, 2, 12.0) {
            a.camera.layout = l;
        }
    }
    let mut done = None;
    ui.horizontal_wrapped(|ui| {
        if ui.button(tr("camera-markers", "Add markers to design")).clicked()
            && let Some(p) = a.report(a.camera.layout.artwork())
        {
            a.add_shape(Shape::path(p, None));
        }
        ui.label(tr("camera-turn", "Camera turned"));
        egui::ComboBox::from_id_salt("turns").width(60.0).selected_text(format!("{}°", u32::from(a.camera.turns) * 90)).show_ui(ui, |ui| {
            for t in 0..4u8 {
                ui.selectable_value(&mut a.camera.turns, t, format!("{}°", u32::from(t) * 90));
            }
        });
        if ui.add_enabled(a.camera.frame.is_some(), egui::Button::new(tr("camera-auto", "Find markers"))).clicked()
            && let (Some(f), Some(c)) = (&a.camera.frame, &a.camera.cal)
        {
            let lens = if f.size() == (c.width, c.height) { Ok(c.intrinsics) } else { c.rescaled(f.width, f.height).map(|c| c.intrinsics) };
            let r = lens.and_then(|l| detect_markers(f, &a.camera.layout, &l, a.camera.turns));
            done = a.report(r);
        }
        if ui.add_enabled(a.camera.frame.is_some(), egui::Button::new(tr("camera-click", "Click them myself"))).clicked() {
            a.camera.click = Click::Markers(vec![]);
        }
    });
    if let Click::Markers(v) = &mut a.camera.click {
        let n = v.len();
        if let Some(q) = a.camera.layout.points.get(n) {
            ui.colored_label(theme::EMBER, format!("{} {} (X {:.0}, Y {:.0})", tr("camera-click-next", "Click marker"), n + 1, q.x, q.y));
        }
        if let (Some(c), Some(f)) = (clicked, &a.camera.frame) {
            v.push(refine_marker(f, c, 25.0).unwrap_or(c));
            if v.len() == a.camera.layout.points.len() {
                done = Some(std::mem::take(v));
                a.camera.click = Click::None;
            }
        }
    }
    if let (Some(px), Some(c)) = (done, a.camera.cal.clone()) {
        // A picture of another size is converted to the size of the calibration.
        let k = a.camera.frame.as_ref().map_or(1.0, |f| f64::from(c.width) / f64::from(f.width));
        let px: Vec<Point> = px.iter().map(|p| Point::new(p.x * k, p.y * k)).collect();
        let r = Alignment::fit(&c, &px, &a.camera.layout.points, &a.now(), &AlignOptions::default());
        if let Some(al) = a.report(r) {
            store(a, "alignment.json", al.to_json());
            a.camera.align = Some(al);
        }
    }
    if let Some(al) = &a.camera.align {
        ui.colored_label(
            if al.max_mm < 1.0 { theme::SAFE } else { theme::WARN },
            format!("{} {:.2} mm, {} {:.2} mm", tr("camera-error", "Average error"), al.rms_mm, tr("camera-max", "largest"), al.max_mm),
        );
        al.warnings.iter().for_each(|w| {
            ui.colored_label(theme::WARN, w);
        });
    }
}
fn head(a: &mut App, ui: &mut Ui, clicked: Option<Point>) {
    let to_design = a.device().to_machine().inverse();
    let pos = a.machine.position_xy().filter(|p| p.1).map(|p| to_design * p.0);
    ui.label(tr(
        "camera-head-text",
        "Burn a small dot and enter its position. Move the head so that the dot appears in different places and click it each time.",
    ));
    ui.horizontal(|ui| {
        Num::new(&mut a.camera.marker.0).suffix("mm").named("dot X").show(ui);
        Num::new(&mut a.camera.marker.1).suffix("mm").named("dot Y").show(ui);
        if ui
            .add_enabled(pos.is_some(), egui::Button::new(tr("use-position", "Use laser position")))
            .on_disabled_hover_text(tr("why-connect", "Connect to a machine first"))
            .clicked()
            && let Some(p) = pos
        {
            a.camera.marker = (p.x, p.y);
        }
    });
    let mut on = matches!(a.camera.click, Click::Head);
    if ui
        .add_enabled(pos.is_some(), egui::Checkbox::new(&mut on, tr("camera-head-click", "Clicks in the picture mark the dot")))
        .on_disabled_hover_text(tr("why-connect", "Connect to a machine first"))
        .changed()
    {
        a.camera.click = if on { Click::Head } else { Click::None };
    }
    if let (true, Some(c), Some(head)) = (on, clicked, pos) {
        let pixel = a.camera.frame.as_ref().and_then(|f| refine_marker(f, c, 25.0).ok()).unwrap_or(c);
        a.camera.seen.push(HeadObservation { head, pixel, marker: Point::new(a.camera.marker.0, a.camera.marker.1) });
    }
    ui.horizontal(|ui| {
        ui.label(format!("{} {}", a.camera.seen.len(), tr("sightings", "sightings")));
        if ui.add_enabled(a.camera.seen.len() >= 2, egui::Button::new(tr("camera-solve", "Calculate"))).clicked()
            && let Some(f) = &a.camera.frame
        {
            let r = HeadAlignment::fit(&a.camera.id(), f.size(), &a.camera.seen, &a.now(), &AlignOptions::default());
            if let Some(h) = a.report(r) {
                store(a, "head.json", h.to_json());
                a.camera.head = Some(h);
            }
        }
        if ui.button(tr("clear", "Clear")).clicked() {
            a.camera.seen.clear();
        }
    });
    let Some(h) = a.camera.head.clone() else { return };
    ui.colored_label(
        theme::SAFE,
        format!(
            "{} {:.2} mm, {} X {:.1} Y {:.1} mm",
            tr("camera-error", "Average error"),
            h.rms_mm,
            tr("offset-name", "offset"),
            h.offset.x,
            h.offset.y
        ),
    );
    ui.separator();
    ui.label(tr(
        "camera-tiles-text",
        "Move the head step by step over the material and take pictures that overlap by a third. They become one large picture.",
    ));
    ui.horizontal(|ui| {
        if ui.add_enabled(pos.is_some() && a.camera.frame.is_some(), egui::Button::new(tr("camera-tile", "Take tile"))).clicked()
            && let (Some(head), Some(frame)) = (pos, a.camera.frame.clone())
        {
            a.camera.tiles.push(Tile { frame, head });
        }
        ui.label(format!("{}", a.camera.tiles.len()));
        if ui
            .add_enabled(!a.camera.tiles.is_empty() && !a.busy("stitch"), egui::Button::new(tr("camera-stitch", "Join pictures")))
            .clicked()
        {
            let t = std::mem::take(&mut a.camera.tiles);
            a.spawn(&tr("job-stitch", "Joining pictures"), "stitch", move |rep| {
                let o = StitchOptions { px_per_mm: (1.0 / h.mm_per_px).min(10.0), allow_gaps: true, ..Default::default() };
                let r = stitch(&t, &h, &o, &mut |f| rep.tick("", f));
                Box::new(move |a| match r {
                    Ok(s) => {
                        s.warnings.iter().for_each(|w| a.toast(Level::Warn, w.clone()));
                        show_overlay(a, s.image, s.region);
                    }
                    Err(e) => {
                        a.camera.tiles = t;
                        a.error(e.to_string());
                    }
                })
            });
        }
        if ui.button(tr("clear", "Clear")).clicked() {
            a.camera.tiles.clear();
        }
    });
}
