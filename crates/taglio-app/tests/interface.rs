//! Drives the real interface without a window: frames are laid out as on screen, and buttons are
//! found by their accessible name and clicked with pointer events.
//!
//! `TAGLIO_SHOTS=folder` also draws pictures, on a graphics adapter without a window.
use eframe::egui::{self, Event, PointerButton, Pos2, RawInput, Rect, pos2, vec2};
use eframe::{egui_wgpu, wgpu};
use std::time::{Duration, Instant};
use taglio_app::app::App;
use taglio_app::dialogs::Dialog;
use taglio_app::panels::{self, Tab};
use taglio_app::{commands, dialogs};
use taglio_device::session::State;
use taglio_library::store::Dirs;

const SIZE: egui::Vec2 = vec2(1400.0, 880.0);

struct Screen {
    ctx: egui::Context,
    app: App,
    /// Name and place of everything a screen reader finds, from the last frame.
    nodes: Vec<(String, egui::Rect)>,
    textures: egui::TexturesDelta,
    last: Option<egui::FullOutput>,
    /// The language belongs to the whole process.
    _alone: std::sync::MutexGuard<'static, ()>,
    _dir: tempfile::TempDir,
}
impl Drop for Screen {
    fn drop(&mut self) {
        // egui insists that nobody forgets these.
        self.textures.clear();
    }
}
impl Screen {
    fn new(language: &str) -> Self {
        static ALONE: std::sync::Mutex<()> = std::sync::Mutex::new(());
        let alone = ALONE.lock().unwrap_or_else(|e| e.into_inner());
        let dir = tempfile::tempdir().unwrap();
        let dirs = Dirs::rooted(dir.path().join("taglio"));
        let mut prefs = taglio_library::prefs::Preferences::default();
        prefs.general.language = Some(language.into());
        taglio_library::store::save(&dirs.preferences_file(), &prefs).unwrap();
        let ctx = egui::Context::default();
        ctx.enable_accesskit();
        let app = App::new(&ctx, dirs);
        let mut s = Self { ctx, app, nodes: vec![], textures: Default::default(), last: None, _alone: alone, _dir: dir };
        s.frames(3);
        s
    }
    fn frame(&mut self, events: Vec<Event>) {
        let input = RawInput { screen_rect: Some(Rect::from_min_size(Pos2::ZERO, SIZE)), events, ..Default::default() };
        let app = &mut self.app;
        let mut out = self.ctx.run_ui(input, |ui| {
            app.logic();
            app.refresh_scene();
            commands::hotkeys(app);
            panels::window(app, ui);
            dialogs::show(app);
        });
        if let Some(u) = out.platform_output.accesskit_update.take() {
            self.nodes = u
                .nodes
                .iter()
                .filter_map(|(_, n)| {
                    let r = n.bounds()?;
                    let name = n.label().or_else(|| n.value())?;
                    Some((name.to_owned(), Rect::from_min_max(pos2(r.x0 as f32, r.y0 as f32), pos2(r.x1 as f32, r.y1 as f32))))
                })
                .collect();
        }
        self.textures.append(std::mem::take(&mut out.textures_delta));
        self.last = Some(out);
    }
    fn frames(&mut self, n: usize) {
        for _ in 0..n {
            self.frame(vec![]);
        }
    }
    fn until(&mut self, what: &str, f: impl Fn(&App) -> bool) {
        let t = Instant::now();
        while !f(&self.app) {
            assert!(t.elapsed() < Duration::from_secs(40), "waiting for: {what}; log: {:#?}", self.app.log);
            std::thread::sleep(Duration::from_millis(5));
            self.frame(vec![]);
        }
    }
    fn click(&mut self, name: &str) {
        self.frames(2);
        let Some((_, r)) = self.nodes.iter().rev().find(|(n, r)| n == name && r.width() > 0.0) else {
            panic!("nothing is called {name:?}: {:?}", self.nodes.iter().map(|n| &n.0).collect::<Vec<_>>());
        };
        let pos = r.center();
        let button = |pressed| Event::PointerButton { pos, button: PointerButton::Primary, pressed, modifiers: Default::default() };
        self.frame(vec![Event::PointerMoved(pos)]);
        self.frame(vec![button(true)]);
        self.frame(vec![button(false)]);
        self.frames(1);
    }
    /// Draws the last frame when pictures are wanted.
    fn picture(&mut self, name: &str) {
        let Some(dir) = std::env::var_os("TAGLIO_SHOTS") else { return };
        // Dialogs fade in.
        self.frames(12);
        let out = self.last.take().unwrap();
        let jobs = self.ctx.tessellate(out.shapes, 1.0);
        let png = render(&jobs, &self.textures);
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(std::path::Path::new(&dir).join(format!("{name}.png")), png).unwrap();
    }
}
fn wait<T>(f: impl Future<Output = T>) -> T {
    let mut f = std::pin::pin!(f);
    let mut c = std::task::Context::from_waker(std::task::Waker::noop());
    loop {
        if let std::task::Poll::Ready(v) = f.as_mut().poll(&mut c) {
            return v;
        }
        std::thread::sleep(Duration::from_millis(1));
    }
}
fn render(jobs: &[egui::ClippedPrimitive], textures: &egui::TexturesDelta) -> Vec<u8> {
    let instance = wgpu::Instance::default();
    let adapter = wait(instance.request_adapter(&Default::default())).expect("a graphics adapter");
    let (device, queue) = wait(adapter.request_device(&Default::default())).unwrap();
    let (w, h) = (SIZE.x as u32, SIZE.y as u32);
    let format = wgpu::TextureFormat::Rgba8Unorm;
    let mut r = egui_wgpu::Renderer::new(&device, format, Default::default());
    for (id, d) in &textures.set {
        d.iter().for_each(|d| r.update_texture(&device, &queue, *id, d));
    }
    let size = wgpu::Extent3d { width: w, height: h, depth_or_array_layers: 1 };
    let target = device.create_texture(&wgpu::TextureDescriptor {
        label: None,
        size,
        mip_level_count: 1,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D2,
        format,
        usage: wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::COPY_SRC,
        view_formats: &[],
    });
    let view = target.create_view(&Default::default());
    let screen = egui_wgpu::ScreenDescriptor { size_in_pixels: [w, h], pixels_per_point: 1.0 };
    let mut enc = device.create_command_encoder(&Default::default());
    let extra = r.update_buffers(&device, &queue, &mut enc, jobs, &screen);
    let pass = enc.begin_render_pass(&wgpu::RenderPassDescriptor {
        color_attachments: &[Some(wgpu::RenderPassColorAttachment {
            view: &view,
            depth_slice: None,
            resolve_target: None,
            ops: wgpu::Operations { load: wgpu::LoadOp::Clear(wgpu::Color::BLACK), store: wgpu::StoreOp::Store },
        })],
        ..Default::default()
    });
    r.render(&mut pass.forget_lifetime(), jobs, &screen);
    let row = (w * 4).next_multiple_of(wgpu::COPY_BYTES_PER_ROW_ALIGNMENT);
    let buffer = device.create_buffer(&wgpu::BufferDescriptor {
        label: None,
        size: u64::from(row * h),
        usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ,
        mapped_at_creation: false,
    });
    let layout = wgpu::TexelCopyBufferLayout { offset: 0, bytes_per_row: Some(row), rows_per_image: None };
    enc.copy_texture_to_buffer(target.as_image_copy(), wgpu::TexelCopyBufferInfo { buffer: &buffer, layout }, size);
    queue.submit(extra.into_iter().chain([enc.finish()]));
    buffer.slice(..).map_async(wgpu::MapMode::Read, |r| r.unwrap());
    device.poll(wgpu::PollType::wait_indefinitely()).unwrap();
    let bytes = buffer.slice(..).get_mapped_range().unwrap().to_vec();
    let data = bytes.chunks(row as usize).flat_map(|l| &l[..w as usize * 4]).copied().collect();
    taglio_camera::Rgba { width: w, height: h, data }.encode_png().unwrap()
}
fn sample(name: &str) -> std::path::PathBuf {
    std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../samples").join(name)
}
#[test]
fn every_panel_and_dialog_can_be_shown() {
    let mut s = Screen::new("en");
    s.app.dialog = None;
    s.app.open(sample("sign.taglio"));
    s.until("the project", |a| a.jobs.is_empty() && a.editor.project().shapes.len() > 4);
    s.app.editor.select_all();
    for beginner in [true, false] {
        s.app.prefs.general.beginner_mode = beginner;
        for t in Tab::ALL {
            panels::focus(&mut s.app, t);
            s.frames(2);
            if !beginner {
                s.picture(&format!("tab-{t:?}").to_lowercase());
            }
        }
    }
    panels::focus(&mut s.app, Tab::Canvas);
    s.picture("window");
    for page in 0..8 {
        s.app.dialog = Some(Dialog::Settings(page));
        s.frames(2);
        assert!(s.app.dialog.is_some(), "settings page {page}");
        s.picture(&format!("settings-{page}"));
    }
    for (name, d) in [("devices", Dialog::Devices), ("about", Dialog::About), ("notes", Dialog::Notes), ("problems", Dialog::Problems)] {
        s.app.dialog = Some(d);
        s.frames(2);
        assert!(s.app.dialog.is_some(), "{name}");
        s.picture(name);
    }
}
#[test]
fn every_symbol_is_in_the_fonts_that_are_shipped() {
    let s = Screen::new("en");
    let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR"));
    let mut text = include_str!("../../taglio-library/i18n/en.ftl").to_owned() + include_str!("../../taglio-library/i18n/it.ftl");
    for f in std::fs::read_dir(root.join("src")).unwrap() {
        text += &std::fs::read_to_string(f.unwrap().path()).unwrap();
    }
    let font = egui::FontId::proportional(14.0);
    let mut missing: Vec<char> =
        text.chars().filter(|c| !c.is_ascii() && *c != '\u{ad}' && !s.ctx.fonts_mut(|f| f.has_glyph(&font, *c))).collect();
    missing.sort_unstable();
    missing.dedup();
    assert!(missing.is_empty(), "{missing:?}");
}
#[test]
fn a_new_user_runs_a_job_on_the_simulator() {
    let mut s = Screen::new("en");
    s.picture("welcome");
    s.click("Try it with the simulator");
    assert!(s.app.dialog.is_none() && s.app.prefs.selected().is_some());
    s.app.open(sample("traces/selection-only.taglio"));
    s.until("the project", |a| a.jobs.is_empty() && a.editor.project().shapes.len() == 2);
    // Fast, so that the real-time simulator needs only moments.
    s.app.edit("Speed", |p, _| {
        p.operations[0].layers[0].speed.0 = 150.0;
        Ok(())
    });
    s.click("Connect");
    s.until("the connection", |a| a.machine.snap.as_ref().is_some_and(|s| s.state == State::Ready));
    assert!(s.app.machine.is_simulator());
    s.frames(3);
    s.picture("connected");
    s.click("Start");
    s.until("the start dialog", |a| matches!(a.dialog, Some(Dialog::Start { .. })));
    s.frames(2);
    s.picture("start");
    s.click("Start now");
    s.until("the start of the job", |a| a.machine.snap.as_ref().is_some_and(|s| s.state != State::Ready));
    s.until("the end of the job", |a| a.machine.snap.as_ref().is_some_and(|s| s.state == State::Ready));
    s.frames(3);
    s.picture("finished");
    assert!(!s.app.log.iter().any(|l| l.contains("Error")), "{:#?}", s.app.log);
}
#[test]
fn the_window_is_mirrored_for_arabic() {
    let mut s = Screen::new("ar");
    s.app.dialog = None;
    s.frames(3);
    s.picture("arabic");
    let place = |s: &Screen, key: &str| {
        let english = if key == "menu-file" { "File" } else { "Edit" };
        let t = taglio_app::i18n::tr(key, english).into_owned();
        s.nodes.iter().find(|n| n.0 == t).unwrap_or_else(|| panic!("{t}")).1.center().x
    };
    assert!(place(&s, "menu-file") > place(&s, "menu-edit") && place(&s, "menu-edit") > SIZE.x / 2.0);
    s.app.dialog = Some(Dialog::Settings(0));
    s.frames(3);
    s.picture("arabic-settings");
    drop(s);
    let s = Screen::new("en");
    assert!(place(&s, "menu-file") < place(&s, "menu-edit"));
}
#[test]
fn lens_correction_and_rotary_view() {
    let mut s = Screen::new("it");
    s.app.dialog = None;
    s.app.open(sample("cup.taglio"));
    s.until("the project", |a| a.jobs.is_empty() && !a.editor.project().shapes.is_empty());
    panels::focus(&mut s.app, Tab::Rotary);
    s.frames(3);
    s.picture("rotary");
    let d = taglio_device::adapters::new_profile("grbl").unwrap();
    let id = d.id;
    s.app.prefs.devices.push(d);
    s.app.prefs.select_device(id).unwrap();
    commands::run(&mut s.app, "galvo-field");
    s.frames(3);
    s.picture("lens");
    s.click("Calcola");
    s.picture("lens-result");
    s.click("Apri il motivo come nuovo progetto");
    s.frames(3);
    assert!(s.app.editor.project().shapes.len() >= 9);
    s.picture("lens-pattern");
}
#[test]
fn a_new_version_is_offered_but_not_while_connected() {
    use taglio_library::updates::{Download, UpdateStatus};
    let mut s = Screen::new("en");
    s.app.dialog = None;
    assert!(!s.app.updates.automatic && !s.app.busy("update"), "tests must not use the network");
    s.app.updates.status = Some(Ok(UpdateStatus::Available {
        version: "9.8.7".parse().unwrap(),
        published: taglio_app::app::clock(),
        notes: "Better in every way.".into(),
        notes_url: None,
        download: Some(Download {
            os: "".into(),
            arch: "".into(),
            url: "https://example.org/x".into(),
            size: 5_000_000,
            sha256: "".into(),
        }),
    }));
    s.click("New version 9.8.7");
    assert!(matches!(s.app.dialog, Some(Dialog::Update)));
    s.picture("update");
    // The test program was not installed, so there must be no button that cannot work.
    assert!(s.nodes.iter().any(|n| n.0.starts_with("This copy was not installed")));
    assert!(!s.nodes.iter().any(|n| n.0 == "Install and restart"));
    s.click("Later");
    assert!(s.app.dialog.is_none());
    s.click("New version 9.8.7");
    taglio_app::settings::add_simulator(&mut s.app);
    s.app.dialog = None;
    s.click("Connect");
    s.until("the connection", |a| a.machine.snap.as_ref().is_some_and(|s| s.state == State::Ready));
    // Setting up the simulator changed the project, so that question comes first.
    s.app.guard(taglio_app::app::After::Restart);
    assert!(matches!(s.app.dialog, Some(Dialog::Unsaved(_))));
    s.frames(2);
    s.click("Discard changes");
    s.frames(2);
    assert!(!s.app.quitting && matches!(s.app.dialog, Some(Dialog::Update)));
    assert!(s.nodes.iter().any(|n| n.0.starts_with("Disconnect the machine")));
}
