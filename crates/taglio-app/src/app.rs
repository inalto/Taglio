//! Application state. Panels read it and change the document only through editor commands.
use crate::camera::CameraPanel;
use crate::canvas::View;
use crate::dialogs::Dialog;
use crate::i18n::tr;
use crate::jobs::{Job, Reporter};
use crate::machine::Machine;
use crate::preview::PreviewState;
use crate::scene::Scene;
use crate::textures::Textures;
use crate::tools::{Tool, ToolState};
use eframe::egui;
use std::path::{Path, PathBuf};
use std::result::Result;
use std::sync::Arc;
use std::time::{Duration, Instant};
use taglio_document::device::DeviceProfile;
use taglio_document::editor::Clip;
use taglio_document::geometry::{Affine, PathData, Point};
use taglio_document::plan::ToolpathPlan;
use taglio_document::resolve::Resolver;
use taglio_document::*;
use taglio_library::art::ArtShelf;
use taglio_library::checklist::Checklist;
use taglio_library::hotkeys::{Hotkeys, Overrides, Platform};
use taglio_library::materials::MaterialLibrary;
use taglio_library::prefs::{Preferences, Theme};
use taglio_library::store::Dirs;
use taglio_text::TextEngine;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Level {
    Info,
    Warn,
    Error,
}
pub struct Toast {
    pub level: Level,
    pub text: String,
    pub at: Instant,
}
/// What to do once unsaved changes have been dealt with.
#[derive(Debug, Clone, PartialEq)]
pub enum After {
    New,
    Open(PathBuf),
    OpenDialog,
    Quit,
    /// Install the downloaded update.
    Restart,
}
/// What to do when a background calculation has finished.
pub type Then = Box<dyn FnOnce(&mut App) + Send>;
pub struct App {
    pub ctx: egui::Context,
    pub editor: Editor,
    pub file: Option<PathBuf>,
    pub view: View,
    pub frame_page: bool,
    pub tool: Tool,
    pub tools: ToolState,
    pub scene: Scene,
    pub textures: Textures,
    pub text: Arc<TextEngine>,
    /// Changes whenever fonts change, so that cached outlines are rebuilt.
    pub text_salt: u64,
    pub text_defaults: TextShape,
    pub focus_text: bool,
    pub filled_view: bool,
    pub show_travel: bool,
    pub cursor: Option<Point>,
    pub status: String,
    pub current_op: Option<OperationId>,
    pub clip: Option<Clip>,
    pub op_clip: Option<Vec<ProcessSettings>>,
    pub keep_aspect: bool,
    pub prefs: Preferences,
    pub dirs: Dirs,
    pub hotkeys: Hotkeys,
    pub materials: MaterialLibrary,
    pub art: ArtShelf,
    pub art_textures: std::collections::HashMap<uuid::Uuid, egui::TextureHandle>,
    pub panel: crate::panels::PanelState,
    pub jobs: Vec<Job>,
    pub toasts: Vec<Toast>,
    pub log: Vec<String>,
    pub plan: Option<Arc<ToolpathPlan>>,
    pub plan_revision: Option<(u64, String)>,
    pub preview: PreviewState,
    pub machine: Machine,
    pub camera: CameraPanel,
    pub production: crate::production::Production,
    pub checklist: Checklist,
    pub updates: crate::update::Updates,
    pub dialog: Option<Dialog>,
    pub dock: egui_dock::DockState<crate::panels::Tab>,
    pub after_save: Option<After>,
    pub quitting: bool,
    pub autosave_at: Instant,
    pub autosave_revision: u64,
    pub prefs_saved: String,
    pub bridge: Option<(taglio_library::bridge::BridgeServer, std::sync::mpsc::Receiver<taglio_library::bridge::BridgeEvent>)>,
}
pub fn clock() -> taglio_library::Time {
    chrono::Utc::now()
}
impl App {
    pub fn new(ctx: &egui::Context, dirs: Dirs) -> Self {
        let mut warnings = vec![];
        let prefs = match taglio_library::store::load_or_default::<Preferences>(&dirs.preferences_file()) {
            Ok(l) => {
                warnings.extend(l.warnings);
                l.value
            }
            Err(e) => {
                warnings.push(format!(
                    "{}: {e}",
                    tr("prefs-damaged", "The preferences could not be read; defaults are used and the file is kept")
                ));
                Preferences::default()
            }
        };
        let materials = match MaterialLibrary::load(&dirs.materials_file()) {
            Ok(Some(l)) => {
                warnings.extend(l.warnings);
                l.value
            }
            Ok(None) => MaterialLibrary::default(),
            Err(e) => {
                warnings.push(e.to_string());
                MaterialLibrary::default()
            }
        };
        let mut hotkeys = Hotkeys::new(crate::commands::hotkey_commands(), Platform::current());
        if dirs.hotkeys_file().exists()
            && let Err(e) = hotkeys.load(&dirs.hotkeys_file())
        {
            warnings.push(e.to_string());
        }
        let mut art = ArtShelf::default();
        for p in &prefs.paths.art_libraries {
            match art.open(p) {
                Ok((_, w)) => warnings.extend(w),
                Err(e) => warnings.push(e.to_string()),
            }
        }
        crate::settings::install_language(&prefs, &dirs);
        let device = prefs.selected().cloned();
        let project = new_project(&prefs, device.as_ref());
        let current_op = project.operations.first().map(|o| o.id);
        let mut a = Self {
            ctx: ctx.clone(),
            editor: Editor::new(project),
            file: None,
            view: View::default(),
            frame_page: true,
            tool: Tool::Select,
            tools: ToolState::default(),
            scene: Scene::default(),
            textures: Textures::default(),
            text: Arc::new(TextEngine::empty()),
            text_salt: 0,
            text_defaults: TextShape::default(),
            focus_text: false,
            filled_view: false,
            show_travel: false,
            cursor: None,
            status: String::new(),
            current_op,
            clip: None,
            op_clip: None,
            keep_aspect: true,
            dock: crate::panels::default_layout(prefs.general.beginner_mode),
            prefs_saved: String::new(),
            prefs,
            dirs,
            hotkeys,
            materials,
            art,
            art_textures: Default::default(),
            panel: Default::default(),
            jobs: vec![],
            toasts: vec![],
            log: vec![],
            plan: None,
            plan_revision: None,
            preview: PreviewState::default(),
            machine: Machine::default(),
            camera: CameraPanel::default(),
            production: Default::default(),
            checklist: Checklist::new(&[]),
            updates: Default::default(),
            dialog: None,
            after_save: None,
            quitting: false,
            autosave_at: Instant::now(),
            autosave_revision: 0,
            bridge: None,
        };
        if let Some(l) = a.prefs.layouts.get("last").and_then(|v| crate::panels::stored_layout(v.clone())) {
            a.dock = l;
        }
        a.updates.register(&a.dirs);
        a.prefs_saved = a.prefs_key();
        a.apply_theme();
        crate::theme::fonts(ctx);
        a.load_fonts();
        for w in warnings {
            a.toast(Level::Warn, w);
        }
        if a.recoverable().is_ok_and(|r| !r.is_empty()) {
            a.dialog = Some(Dialog::Recovery(None));
        } else if a.prefs.devices.is_empty() {
            a.dialog = Some(Dialog::Welcome);
        }
        a
    }
    pub fn prefs_key(&self) -> String {
        serde_json::to_string(&self.prefs).unwrap_or_default()
    }
    pub fn dark(&self) -> bool {
        match self.prefs.appearance.theme {
            Theme::Light => false,
            Theme::Dark | Theme::HighContrast => true,
            Theme::System => self.ctx.system_theme().is_none_or(|t| t == egui::Theme::Dark),
        }
    }
    pub fn apply_theme(&self) {
        crate::theme::apply(
            &self.ctx,
            self.dark(),
            self.prefs.appearance.theme == Theme::HighContrast,
            self.prefs.appearance.ui_scale as f32,
        );
    }
    fn load_fonts(&mut self) {
        let extra = self.prefs.paths.fonts.clone();
        self.spawn(&tr("job-fonts", "Reading fonts"), "fonts", move |_| {
            let mut e = TextEngine::system();
            let mut errors = vec![];
            for p in extra {
                let r = std::fs::read(&p).map_err(|e| e.to_string()).and_then(|b| {
                    if p.extension().is_some_and(|x| x.eq_ignore_ascii_case("shx")) {
                        e.add_shx(&p.file_name().unwrap_or_default().to_string_lossy(), &b).map_err(|e| e.to_string())
                    } else {
                        e.add_font_bytes(b).map(drop).map_err(|e| e.to_string())
                    }
                });
                if let Err(m) = r {
                    errors.push(format!("{}: {m}", p.display()));
                }
            }
            Box::new(move |a| {
                a.text = Arc::new(e);
                a.text_salt += 1;
                errors.into_iter().for_each(|m| a.toast(Level::Warn, m));
            })
        });
    }
    pub fn reload_fonts(&mut self) {
        self.load_fonts();
    }
    pub fn device(&self) -> DeviceProfile {
        self.prefs.selected().cloned().unwrap_or_else(|| {
            let (width, height) = self.editor.project().workspace;
            DeviceProfile { id: DeviceId::from_name("offline"), width, height, ..Default::default() }
        })
    }
    /// Local date and time for variable text; whole minutes so that cached outlines stay valid.
    pub fn now(&self) -> String {
        chrono::Local::now().format("%Y-%m-%dT%H:%M:00").to_string()
    }
    // ----- messages
    pub fn toast(&mut self, level: Level, text: impl Into<String>) {
        let text = crate::messages::localize(&text.into());
        self.log.push(format!("{} {level:?} {text}", chrono::Local::now().format("%H:%M:%S")));
        if self.log.len() > 2000 {
            self.log.drain(..500);
        }
        if self.toasts.last().is_none_or(|t| t.text != text) {
            self.toasts.push(Toast { level, text, at: Instant::now() });
        }
        self.ctx.request_repaint();
    }
    pub fn info(&mut self, t: impl Into<String>) {
        self.toast(Level::Info, t);
    }
    pub fn error(&mut self, t: impl Into<String>) {
        self.toast(Level::Error, t);
    }
    pub fn report<T, E: std::fmt::Display>(&mut self, r: Result<T, E>) -> Option<T> {
        match r {
            Ok(v) => Some(v),
            Err(e) => {
                self.error(e.to_string());
                None
            }
        }
    }
    // ----- document
    pub fn with_resolver<T>(&self, f: impl FnOnce(&Resolver) -> T) -> T {
        let p = self.editor.project();
        f(&Resolver::new(&*self.text, p, &self.now()))
    }
    pub fn refresh_scene(&mut self) {
        let p = self.editor.project().clone();
        let now = self.now();
        // The clock only matters when some text uses it; hashing the minute keeps dates current.
        let salt =
            self.text_salt.wrapping_mul(1 << 20) ^ (content_hash(&now).bytes().take(8).fold(0u64, |a, b| a.wrapping_mul(31) + b as u64));
        self.scene.update(&p, self.editor.revision(), salt, &Resolver::new(&*self.text, &p, &now));
    }
    pub fn edit(&mut self, label: &str, f: impl FnOnce(&mut Project, &mut Selection) -> taglio_document::Result<()>) -> bool {
        let r = self.editor.edit(label, f);
        self.report(r).is_some()
    }
    pub fn edit_key(
        &mut self,
        label: &str,
        key: &str,
        f: impl FnOnce(&mut Project, &mut Selection) -> taglio_document::Result<()>,
    ) -> bool {
        let r = self.editor.edit_with(label, Some(key), f);
        self.report(r).is_some()
    }
    pub fn apply<T>(&mut self, f: impl FnOnce(&mut Editor) -> taglio_document::Result<T>) -> Option<T> {
        let r = f(&mut self.editor);
        self.report(r)
    }
    /// Run an arrange command that needs outlines.
    pub fn arrange<T>(&mut self, f: impl FnOnce(&mut Editor, &Resolver) -> taglio_document::Result<T>) -> Option<T> {
        let p = self.editor.project().clone();
        let text = self.text.clone();
        let now = self.now();
        let r = f(&mut self.editor, &Resolver::new(&*text, &p, &now));
        self.report(r)
    }
    pub fn add_shape(&mut self, mut s: Shape) {
        let raster = s.is_raster();
        let current = self.current_op.filter(|o| self.editor.project().operation(*o).is_some());
        let r = self.editor.edit("Add shape", |p, sel| {
            let is_image = |o: &Operation| o.layers.iter().any(|l| l.mode == ProcessMode::Image);
            let op = match current
                .and_then(|c| p.operation(c))
                .filter(|o| is_image(o) == raster)
                .or_else(|| p.operations.iter().find(|o| is_image(o) == raster))
            {
                Some(o) => o.id,
                None => {
                    let used: Vec<_> = p.operations.iter().map(|o| o.color).collect();
                    let color = PALETTE.into_iter().find(|c| !used.contains(c)).unwrap_or(PALETTE[0]);
                    p.operation_for_color(color, if raster { ProcessMode::Image } else { ProcessMode::Line })
                }
            };
            s.set_operation(Some(op));
            sel.clear();
            sel.insert(s.id);
            p.shapes.push(Arc::new(s));
            Ok(op)
        });
        if let Some(op) = self.report(r) {
            self.current_op = Some(op);
        }
    }
    /// Convert the selection to paths and map every outline in design space.
    pub fn map_selection(&mut self, label: &str, f: impl Fn(&PathData) -> Result<PathData, String>) {
        let p = self.editor.project().clone();
        let text = self.text.clone();
        let now = self.now();
        let r = Resolver::new(&*text, &p, &now);
        self.edit(label, |p, sel| {
            if sel.is_empty() {
                return Err(DocumentError::NothingSelected);
            }
            for id in sel.iter() {
                let s = p.find_mut(*id)?;
                if s.locked {
                    return Err(DocumentError::Locked(s.label().into()));
                }
                let path = f(&arrange::world_path(&r, s)?).map_err(DocumentError::Invalid)?;
                let mut op = None;
                s.walk(&mut |x| op = op.or(x.operation));
                if !matches!(s.kind, ShapeKind::Path { .. }) {
                    s.backup = Some(Box::new(s.kind.clone()));
                }
                s.kind = ShapeKind::Path { path: Arc::new(path) };
                s.operation = op;
                s.transform = Affine::IDENTITY;
            }
            Ok(())
        });
    }
    // ----- background jobs
    pub fn spawn(
        &mut self,
        title: &str,
        kind: &'static str,
        f: impl FnOnce(&Reporter) -> Box<dyn FnOnce(&mut App) + Send> + Send + 'static,
    ) {
        self.jobs.push(Job::spawn(&self.ctx, title, kind, f));
    }
    pub fn busy(&self, kind: &str) -> bool {
        self.jobs.iter().any(|j| j.kind == kind)
    }
    fn poll_jobs(&mut self) {
        let mut i = 0;
        while i < self.jobs.len() {
            if let Some(apply) = self.jobs[i].poll() {
                self.jobs.remove(i);
                apply(self);
            } else {
                i += 1;
            }
        }
    }
    // ----- files
    pub fn title(&self) -> String {
        let name = self
            .file
            .as_ref()
            .and_then(|f| f.file_name())
            .map_or_else(|| tr("untitled", "Untitled").into_owned(), |n| n.to_string_lossy().into_owned());
        format!("{}{name} — Taglio", if self.editor.is_dirty() { "• " } else { "" })
    }
    /// Run `next`, asking first when there are unsaved changes.
    pub fn guard(&mut self, next: After) {
        if self.editor.is_dirty() {
            self.dialog = Some(Dialog::Unsaved(next));
        } else {
            self.proceed(next);
        }
    }
    pub fn proceed(&mut self, next: After) {
        match next {
            After::New => {
                let p = new_project(&self.prefs, self.prefs.selected());
                self.replace(p, None);
            }
            After::OpenDialog => {
                let mut d = rfd::FileDialog::new().add_filter("Taglio", &["taglio"]);
                if let Some(p) = &self.prefs.paths.projects {
                    d = d.set_directory(p);
                }
                if let Some(p) = d.pick_file() {
                    self.open(p);
                }
            }
            After::Open(p) => self.open(p),
            After::Restart => crate::update::restart(self),
            After::Quit => {
                if self.machine.job_active() {
                    self.dialog = Some(Dialog::QuitWhileRunning);
                } else {
                    self.quitting = true;
                    self.ctx.send_viewport_cmd(egui::ViewportCommand::Close);
                }
            }
        }
    }
    pub fn replace(&mut self, p: Project, file: Option<PathBuf>) {
        self.checklist = Checklist::new(&p.checklist);
        self.current_op = p.operations.first().map(|o| o.id);
        let notes = taglio_library::checklist::notes_on_open(&p).is_some();
        self.editor = Editor::new(p);
        self.file = file;
        self.scene.clear();
        self.textures.clear();
        self.plan = None;
        self.plan_revision = None;
        self.tools.reset();
        self.tool = Tool::Select;
        self.frame_page = true;
        self.autosave_revision = self.editor.revision();
        if notes {
            self.dialog = Some(Dialog::Notes);
        }
    }
    pub fn open(&mut self, path: PathBuf) {
        // The list of recent files must work from every folder.
        let path = std::path::absolute(&path).unwrap_or(path);
        self.spawn(&tr("job-open", "Opening project"), "file", move |r| {
            let r = taglio_io::native::load_with(&path, &mut |f| r.tick("", f));
            Box::new(move |a| match r {
                Ok(l) => {
                    a.replace(l.project, Some(path.clone()));
                    a.prefs.recent.add(&path, clock());
                    l.warnings.into_iter().for_each(|w| a.toast(Level::Warn, w));
                    if !a.editor.project().missing_resources().is_empty() {
                        a.dialog = Some(Dialog::Missing);
                    }
                }
                Err(e) => a.error(e.to_string()),
            })
        });
    }
    pub fn save(&mut self, as_new: bool, then: Option<After>) {
        let path = match self.file.clone().filter(|_| !as_new) {
            Some(p) => p,
            None => {
                let mut d =
                    rfd::FileDialog::new().add_filter("Taglio", &["taglio"]).set_file_name(if self.editor.project().name.is_empty() {
                        "project.taglio".into()
                    } else {
                        format!("{}.taglio", self.editor.project().name)
                    });
                if let Some(p) = &self.prefs.paths.projects {
                    d = d.set_directory(p);
                }
                let Some(p) = d.save_file() else { return };
                if p.extension().is_none() { p.with_extension("taglio") } else { p }
            }
        };
        let (p, rev) = (self.editor.project().clone(), self.editor.revision());
        self.spawn(&tr("job-save", "Saving project"), "file", move |r| {
            let r = taglio_io::native::save_with(&path, &p, &mut |f| r.tick("", f));
            Box::new(move |a| match r {
                Ok(()) => {
                    a.prefs.recent.add(&path, clock());
                    a.file = Some(path);
                    if a.editor.revision() == rev {
                        a.editor.mark_saved();
                        let _ = a.autosave().clear(a.editor.project().id);
                    }
                    a.status = tr("saved", "Project saved").into_owned();
                    if let Some(n) = then {
                        a.guard(n);
                    }
                }
                Err(e) => a.error(e.to_string()),
            })
        });
    }
    pub fn autosave(&self) -> taglio_io::native::Autosave {
        taglio_io::native::Autosave::new(self.dirs.data.join("recovery"), self.prefs.autosave.keep as usize)
    }
    pub fn recoverable(&self) -> taglio_io::Result<Vec<taglio_io::native::Recoverable>> {
        self.autosave().list()
    }
    fn tick_autosave(&mut self) {
        let s = &self.prefs.autosave;
        if !s.enabled || self.autosave_at.elapsed() < Duration::from_secs(s.interval_s.max(10) as u64) || self.busy("autosave") {
            return;
        }
        self.autosave_at = Instant::now();
        if !self.editor.is_dirty() || self.editor.revision() == self.autosave_revision {
            return;
        }
        self.autosave_revision = self.editor.revision();
        let (p, a, orig) = (self.editor.project().clone(), self.autosave(), self.file.clone());
        self.spawn(&tr("job-autosave", "Saving recovery copy"), "autosave", move |_| {
            let r = a.snapshot(&p, orig.as_deref(), clock().timestamp_millis() as u64);
            Box::new(move |a| {
                a.report(r.map_err(|e| format!("{}: {e}", tr("autosave-failed", "The recovery copy could not be written"))));
            })
        });
    }
    pub fn import(&mut self, path: PathBuf, options: taglio_io::ImportOptions) {
        if path.extension().is_some_and(|e| e.eq_ignore_ascii_case("taglio")) {
            return self.guard(After::Open(path));
        }
        self.spawn(
            &format!("{} {}", tr("job-import", "Importing"), path.file_name().unwrap_or_default().to_string_lossy()),
            "import",
            move |r| {
                let out = taglio_io::import(&path, &options, &mut |f| r.tick("", f));
                Box::new(move |a| match out {
                    Ok(i) => {
                        let page = a.editor.project().workspace_rect();
                        let r = a.editor.edit("Import", |p, sel| {
                            let ids = taglio_library::art::insert_fragment(
                                &i.project,
                                p,
                                (0.0, 0.0),
                                taglio_library::art::OperationPolicy::MatchColor,
                            );
                            *sel = ids.into_iter().collect();
                            Ok(())
                        });
                        if a.report(r).is_none() {
                            return;
                        }
                        a.refresh_scene();
                        // Artwork far outside the page is brought into view.
                        if let Some(b) = a.scene.bounds(a.editor.selection().iter().copied())
                            && b.intersect(page).is_zero_area()
                            && b.width() < 1e6
                        {
                            let d = page.center() - b.center();
                            a.apply(|e| e.transform_selection(Affine::translate(d), "Import", None));
                        }
                        a.dialog = Some(Dialog::Report { title: tr("import-report", "Import report").into_owned(), report: i.report });
                    }
                    Err(e) => a.error(e.to_string()),
                })
            },
        );
    }
    // ----- planning
    /// True when the current plan matches document, device and alignment.
    pub fn plan_is_current(&self) -> bool {
        self.plan.is_some()
            && self
                .plan_revision
                .as_ref()
                .is_some_and(|(r, d)| *r == self.editor.revision() && *d == taglio_device::device_hash(&self.device()))
    }
    pub fn request_plan(&mut self, then: Option<Then>) {
        self.jobs.iter().filter(|j| j.kind == "plan").for_each(Job::cancel);
        let (p, sel, dev, text, now) =
            (self.editor.project().clone(), self.editor.selection().clone(), self.device(), self.text.clone(), self.now());
        let rev = (self.editor.revision(), taglio_device::device_hash(&dev));
        let origin = self.machine.origin_for(p.job.start);
        self.spawn(&tr("job-plan", "Planning toolpaths"), "plan", move |rep| {
            let r = make_plan(&p, &sel, &dev, &text, &now, origin, &mut |s, f| rep.tick(s, f));
            Box::new(move |a| match r {
                Ok(plan) => {
                    a.preview.reset(&plan);
                    a.plan = Some(Arc::new(plan));
                    a.plan_revision = Some(rev);
                    if let Some(f) = then {
                        f(a);
                    }
                }
                Err(e) => a.toast(if e == PLAN_CANCELLED { Level::Info } else { Level::Error }, e),
            })
        });
    }
    // ----- lifecycle
    pub fn drop_files(&mut self) {
        let files: Vec<PathBuf> = self.ctx.input(|i| i.raw.dropped_files.iter().map(|f| f.path().to_path_buf()).collect());
        for f in files {
            self.import(f, self.import_options());
        }
    }
    pub fn import_options(&self) -> taglio_io::ImportOptions {
        taglio_io::ImportOptions { tolerance: self.prefs.editing.curve_tolerance, unit_mm: self.panel.import_unit, ..Default::default() }
    }
    pub fn logic(&mut self) {
        self.poll_jobs();
        self.drop_files();
        self.tick_autosave();
        crate::machine::poll(self);
        crate::settings::poll_bridge(self);
        crate::update::tick(self);
        if self.ctx.input(|i| i.viewport().close_requested()) && !self.quitting {
            self.ctx.send_viewport_cmd(egui::ViewportCommand::CancelClose);
            self.guard(After::Quit);
        }
        let title = self.title();
        if self.panel.title != title {
            self.panel.title.clone_from(&title);
            self.ctx.send_viewport_cmd(egui::ViewportCommand::Title(title));
        }
        if !self.jobs.is_empty() {
            self.ctx.request_repaint_after(Duration::from_millis(80));
        }
        self.ctx.request_repaint_after(Duration::from_secs(5));
    }
    pub fn persist(&mut self) {
        if let Ok(v) = serde_json::to_value(&self.dock) {
            self.prefs.layouts.insert("last".into(), v);
        }
        let key = self.prefs_key();
        if key != self.prefs_saved {
            let r = self.prefs.save(&self.dirs.preferences_file());
            if self.report(r).is_some() {
                self.prefs_saved = key;
            }
        }
    }
    pub fn save_materials(&mut self) {
        let r = self.materials.save(&self.dirs.materials_file());
        self.report(r);
    }
    pub fn save_hotkeys(&mut self) {
        let r = self.hotkeys.save(&self.dirs.hotkeys_file());
        self.report(r);
    }
    pub fn overrides(&self) -> Overrides {
        self.hotkeys.overrides().clone()
    }
    pub fn laser_to_design_point(&mut self, at: Point) {
        crate::machine::move_to_design(self, at);
    }
}
pub const PLAN_CANCELLED: &str = "planning was cancelled";
pub fn new_project(prefs: &Preferences, device: Option<&DeviceProfile>) -> Project {
    let (w, h) = device.map_or((400.0, 400.0), |d| (d.width, d.height));
    let mut p = Project::new(w, h);
    p.device = device.map(|d| d.id);
    p.units = prefs.general.units;
    p.speed_units = prefs.general.speed_units;
    let e = &prefs.editing;
    p.grid = Grid {
        spacing: e.grid_spacing,
        visible: true,
        snap_grid: e.snap_to_grid,
        snap_objects: e.snap_to_objects,
        snap_guides: e.snap_to_guides,
    };
    p.optimization.curve_tolerance = e.curve_tolerance;
    p
}
/// Everything between a document and a plan ready to encode, including print-and-cut and rotary.
pub fn make_plan(
    p: &Project,
    sel: &Selection,
    dev: &DeviceProfile,
    text: &TextEngine,
    now: &str,
    origin: Option<Point>,
    progress: &mut dyn FnMut(&str, f64) -> bool,
) -> Result<ToolpathPlan, String> {
    let alignment = if p.print_and_cut.enabled {
        taglio_camera::print_and_cut::print_and_cut(&p.print_and_cut, &Default::default()).map_err(|e| e.to_string())?.transform
    } else {
        Affine::IDENTITY
    };
    let r = Resolver::new(text, p, now);
    let plan = taglio_planner::plan(
        &taglio_planner::PlanInput { project: p, resolver: &r, device: dev, selection: sel, alignment, origin_position: origin },
        progress,
    )
    .map_err(|e| e.to_string())?;
    use taglio_production::rotary;
    let turning = p.rotary.enabled;
    let steps = p.rotary.axis == taglio_document::Axis::Z;
    let correction = crate::galvo::active(dev)?;
    if turning && !steps && correction.is_some() {
        return Err("the lens correction cannot be used with a rotary in place of X or Y; switch one of them off".into());
    }
    let plan = match turning {
        false => plan,
        true if steps => {
            if !dev.can(taglio_document::device::Capability::ZAxis) {
                return Err("the rotary is set to the Z axis, but the device settings have no Z axis".into());
            }
            rotary::step_plan(&plan, &p.rotary, dev.machine_bounds().center()).map_err(|e| e.to_string())?
        }
        true => rotary::apply_to_plan(&plan, &p.rotary).map_err(|e| e.to_string())?,
    };
    match correction {
        Some(c) => rotary::correct_field(&plan, &c, crate::galvo::to_field(dev)).map_err(|e| e.to_string()),
        None => Ok(plan),
    }
}
pub fn file_stem(p: Option<&Path>) -> String {
    p.and_then(|p| p.file_stem()).map_or_else(|| "taglio".into(), |s| s.to_string_lossy().into_owned())
}
