//! Looks for new versions, downloads and installs them.
//!
//! Only files named in a manifest signed with the publisher's key are installed. The system's own
//! programs do the work: curl downloads, and the setup program, the disk image or `install.sh` of the
//! new version replaces the old one. Nothing is installed while a machine is connected.
use crate::app::{After, App, clock};
use crate::dialogs::Dialog;
use crate::i18n::tr;
use crate::jobs::Reporter;
use crate::theme;
use eframe::egui::{self, RichText, Ui};
use std::fs::File;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::{Duration, Instant, SystemTime};
use taglio_library::store::Dirs;
use taglio_library::updates::{self, Download, UpdateStatus};

/// Hexadecimal Ed25519 key that belongs to the key releases are signed with.
const KEY: &str = include_str!("../../../packaging/update/public-key.txt");
/// The signature is at the same address with `.sig` added.
const ADDRESS: &str = "https://raw.githubusercontent.com/inalto/Taglio/main/packaging/update/update.json";
const RELEASES: &str = "https://github.com/inalto/Taglio/releases";
const DAY: Duration = Duration::from_secs(24 * 3600);

/// How this copy was installed, which decides how it is replaced.
#[derive(Debug, Clone, PartialEq)]
pub enum Method {
    /// Folder of the Windows setup program.
    Setup(PathBuf),
    /// Application bundle on a Mac.
    Bundle(PathBuf),
    /// The prefix given to `install.sh`.
    Prefix(PathBuf),
}
impl Method {
    /// `None` for copies that were only unpacked or built from source.
    pub fn of(exe: &Path, os: &str) -> Option<Self> {
        let dir = exe.parent()?;
        match os {
            "windows" => dir.join("unins000.exe").is_file().then(|| Self::Setup(dir.into())),
            "macos" => {
                let app = dir.parent()?.parent()?;
                // Programs started from the disk image or from a quarantined folder are on a read-only place.
                let fixed = !app.starts_with("/Volumes") && !app.components().any(|c| c.as_os_str() == "AppTranslocation");
                (dir.ends_with("Contents/MacOS") && app.extension().is_some_and(|e| e == "app") && fixed).then(|| Self::Bundle(app.into()))
            }
            _ => {
                let prefix = dir.parent()?;
                (dir.ends_with("bin") && prefix.join("share/applications/taglio.desktop").is_file()).then(|| Self::Prefix(prefix.into()))
            }
        }
    }
    fn here() -> Option<Self> {
        Self::of(&std::env::current_exe().ok()?, std::env::consts::OS)
    }
    /// The program that finishes the update once this one has ended, and opens Taglio again.
    fn command(&self, file: &Path, project: Option<&Path>) -> Command {
        if let Self::Setup(dir) = self {
            let mut c = Command::new(file);
            // Another program using the files is never closed: it could be a Taglio running a job.
            c.args(["/SILENT", "/SP-", "/NORESTART", "/NOCLOSEAPPLICATIONS", "/reopen=1"]);
            let with = |name: &str, p: &Path| {
                let mut s = std::ffi::OsString::from(name);
                s.push(p);
                s
            };
            c.arg(with("/DIR=", dir));
            if let Some(p) = project {
                c.arg(with("/project=", p));
            }
            return c;
        }
        // The old window needs a moment to close its files.
        let mut c = Command::new("/bin/sh");
        c.args(["-c", "sleep 1; exec \"$0\" \"$@\""]);
        match self {
            Self::Bundle(app) => c.args(["/usr/bin/open", "-n"]).arg(app).args(project.map(|_| "--args")),
            Self::Prefix(p) => c.arg(p.join("bin/taglio")),
            Self::Setup(_) => unreachable!("handled above"),
        };
        c.args(project);
        c
    }
}
/// A downloaded update that waits for the restart.
struct Ready {
    method: Method,
    file: PathBuf,
    download: Download,
}
#[derive(Default)]
pub struct Updates {
    /// Look once a day without being asked; off in tests and automated runs.
    pub automatic: bool,
    pub status: Option<Result<UpdateStatus, String>>,
    problem: Option<String>,
    ready: Option<Ready>,
    /// Started when the window has closed.
    pub at_exit: Option<Command>,
    next: Option<Instant>,
    alone: Option<File>,
}
// ----- other windows
fn open_lock(dirs: &Dirs) -> Option<File> {
    std::fs::create_dir_all(&dirs.data).ok()?;
    File::options().create(true).truncate(false).write(true).read(true).open(dirs.data.join("open.lock")).ok()
}
impl Updates {
    /// Every running Taglio holds a shared lock, so that an update can tell whether it is the only one.
    pub fn register(&mut self, dirs: &Dirs) {
        self.alone = open_lock(dirs).filter(|f| f.try_lock_shared().is_ok());
    }
    fn only_window(&self) -> bool {
        let Some(f) = &self.alone else { return true };
        let _ = f.unlock();
        let r = f.try_lock().is_ok();
        let _ = f.unlock();
        let _ = f.try_lock_shared();
        r
    }
}
// ----- network
fn quiet(c: &mut Command) -> &mut Command {
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        // CREATE_NO_WINDOW: no console flashes up.
        c.creation_flags(0x0800_0000);
    }
    c.stdin(Stdio::null())
}
fn curl(url: &str, limit: u64) -> Result<Command, String> {
    if !url.starts_with("https://") {
        return Err(tr("update-https", "The address must begin with https://").into_owned());
    }
    let mut c = Command::new("curl");
    // -q: settings in the user's .curlrc could weaken the connection.
    c.args(["-q", "-fsSL", "--proto", "=https", "--proto-redir", "=https", "--connect-timeout", "20", "-A", "taglio"]);
    c.args(["--speed-limit", "500", "--speed-time", "30", "--max-filesize", &limit.to_string(), "--url", url]);
    quiet(&mut c);
    Ok(c)
}
fn run(c: &mut Command) -> Result<Vec<u8>, String> {
    let name = Path::new(c.get_program()).file_name().unwrap_or_default().to_string_lossy().into_owned();
    let o = quiet(c).output().map_err(|e| format!("{name}: {e}"))?;
    if o.status.success() {
        return Ok(o.stdout);
    }
    let text = String::from_utf8_lossy(&o.stderr).trim().to_owned();
    Err(if text.is_empty() { format!("{name}: {}", o.status) } else { text })
}
fn judge(manifest: &[u8], sig: &[u8]) -> Result<UpdateStatus, String> {
    let bad = || "the public key is not valid".to_owned();
    let key = updates::public_key(KEY).ok_or_else(bad)?;
    let system = (std::env::consts::OS, std::env::consts::ARCH);
    updates::check(env!("CARGO_PKG_VERSION"), manifest, sig, &key, clock(), system, false).map_err(|e| e.to_string())
}
/// The answer is kept for a day, so that starting Taglio often does not ask often.
fn look(url: &str, cache: &Path, fresh: bool) -> Result<UpdateStatus, String> {
    let (m, s) = (cache.join("update.json"), cache.join("update.json.sig"));
    let recent = |p: &Path| SystemTime::now().duration_since(p.metadata().ok()?.modified().ok()?).ok().filter(|t| *t < DAY);
    if !fresh
        && recent(&s).is_some()
        && let (Ok(m), Ok(s)) = (std::fs::read(&m), std::fs::read(&s))
        && let Ok(r) = judge(&m, &s)
    {
        return Ok(r);
    }
    let manifest = run(&mut curl(url, 1_000_000)?)?;
    let sig = run(&mut curl(&format!("{url}.sig"), 1000)?)?;
    let r = judge(&manifest, &sig)?;
    // Without the copy the next start only asks again.
    let _ = std::fs::create_dir_all(cache).and_then(|()| std::fs::write(&m, &manifest)).and_then(|()| std::fs::write(&s, &sig));
    Ok(r)
}
/// `asked`: the user pressed the button, so problems are shown and the kept answer is not used.
pub fn check(a: &mut App, asked: bool) {
    if a.busy("update") {
        return;
    }
    let url = a.prefs.general.update_url.clone().unwrap_or_else(|| ADDRESS.into());
    let cache = a.dirs.cache.join("updates");
    a.spawn(&tr("job-update", "Checking for updates"), "update", move |_| {
        let r = look(&url, &cache, asked);
        Box::new(move |a| match r {
            Err(e) if !asked => a.log.push(format!("{} {e}", tr("job-update", "Checking for updates"))),
            r => a.updates.status = Some(r),
        })
    });
}
/// Called for every frame.
pub fn tick(a: &mut App) {
    let due = a.updates.next.is_none_or(|t| Instant::now() > t);
    if a.updates.automatic && a.prefs.general.automatic_updates && due && a.updates.ready.is_none() {
        a.updates.next = Some(Instant::now() + Duration::from_secs(3600));
        check(a, false);
    }
}
fn download(d: &Download, dir: &Path, rep: &Reporter) -> Result<PathBuf, String> {
    let text = |e: std::io::Error| format!("{}: {e}", dir.display());
    let _ = std::fs::remove_dir_all(dir);
    std::fs::create_dir_all(dir).map_err(text)?;
    let name = d.url.rsplit('/').next().unwrap_or_default();
    let plain = !name.is_empty() && !name.starts_with('.') && name.bytes().all(|b| b.is_ascii_alphanumeric() || b"._-".contains(&b));
    let file = dir.join(if plain { name } else { "update.bin" });
    let mut c = curl(&d.url, d.size)?;
    let mut child = c.arg("-o").arg(&file).stdout(Stdio::null()).stderr(Stdio::piped()).spawn().map_err(|e| format!("curl: {e}"))?;
    while child.try_wait().map_err(text)?.is_none() {
        let have = file.metadata().map_or(0, |m| m.len());
        if !rep.tick("", have as f64 / d.size.max(1) as f64) {
            let _ = child.kill();
            let _ = child.wait();
            return Err(CANCELLED.into());
        }
        std::thread::sleep(Duration::from_millis(100));
    }
    let o = child.wait_with_output().map_err(text)?;
    if !o.status.success() {
        return Err(String::from_utf8_lossy(&o.stderr).trim().to_owned());
    }
    verified(d, &file)?;
    Ok(file)
}
const CANCELLED: &str = "the update was cancelled";
fn verified(d: &Download, file: &Path) -> Result<(), String> {
    let b = std::fs::read(file).map_err(|e| format!("{}: {e}", file.display()))?;
    if updates::matches(d, &b) { Ok(()) } else { Err("the downloaded file is not the published one; it was not installed".into()) }
}
// ----- installing
/// Replaces the files on Mac and Linux, where a running program allows it. On Windows the setup
/// program does it after the restart was confirmed.
pub fn replace(m: &Method, file: &Path) -> Result<(), String> {
    let dir = file.parent().ok_or("no folder")?;
    match m {
        Method::Setup(_) => Ok(()),
        Method::Prefix(prefix) => {
            run(Command::new("tar").arg("-xzf").arg(file).arg("-C").arg(dir))?;
            let entries = std::fs::read_dir(dir).map_err(|e| e.to_string())?;
            let script = entries.flatten().map(|e| e.path().join("install.sh")).find(|p| p.is_file()).ok_or("install.sh is missing")?;
            run(Command::new("/bin/sh").arg(script).env("PREFIX", prefix)).map(drop)
        }
        Method::Bundle(app) => {
            let mount = dir.join("image");
            std::fs::create_dir_all(&mount).map_err(|e| e.to_string())?;
            run(Command::new("/usr/bin/hdiutil")
                .args(["attach", "-quiet", "-nobrowse", "-readonly", "-mountpoint"])
                .arg(&mount)
                .arg(file))?;
            let r = swap(&mount.join("Taglio.app"), app);
            let _ = run(Command::new("/usr/bin/hdiutil").args(["detach", "-quiet", "-force"]).arg(&mount));
            r
        }
    }
}
/// The new bundle is complete and checked before the old one is moved; if that fails, the old one stays.
fn swap(new: &Path, app: &Path) -> Result<(), String> {
    let place = app.parent().ok_or("no folder")?;
    let (staged, old) = (place.join(".Taglio-new.app"), place.join(".Taglio-old.app"));
    let text = |e: std::io::Error| format!("{}: {e}", place.display());
    let clear = |p: &Path| if p.exists() { std::fs::remove_dir_all(p).map_err(text) } else { Ok(()) };
    clear(&staged)?;
    clear(&old)?;
    let ready = run(Command::new("/usr/bin/ditto").arg(new).arg(&staged))
        .and_then(|_| run(Command::new("/usr/bin/codesign").args(["--verify", "--deep", "--strict"]).arg(&staged)));
    if let Err(e) = ready {
        let _ = clear(&staged);
        return Err(e);
    }
    std::fs::rename(app, &old).map_err(text)?;
    if let Err(e) = std::fs::rename(&staged, app) {
        let _ = std::fs::rename(&old, app);
        return Err(text(e));
    }
    let _ = clear(&old);
    Ok(())
}
/// Why nothing may be installed now.
fn obstacle(a: &App) -> Option<String> {
    if a.machine.session().is_some() {
        Some(tr("update-connected", "Disconnect the machine before installing the update.").into_owned())
    } else if !a.updates.only_window() {
        Some(tr("update-windows", "Close the other Taglio windows before installing the update.").into_owned())
    } else {
        None
    }
}
fn install(a: &mut App, d: Download, method: Method) {
    a.updates.problem = obstacle(a);
    if a.updates.problem.is_some() || a.busy("update-install") {
        return;
    }
    let dir = a.dirs.cache.join("updates").join("files");
    a.spawn(&tr("job-update-install", "Downloading the update"), "update-install", move |rep| {
        let r = download(&d, &dir, rep);
        Box::new(move |a| match r {
            Ok(file) => {
                a.updates.ready = Some(Ready { method, file, download: d });
                a.guard(After::Restart);
            }
            Err(e) if e == CANCELLED => {}
            Err(e) => a.updates.problem = Some(e),
        })
    });
}
/// Unsaved changes were dealt with: install and start again.
pub fn restart(a: &mut App) {
    a.updates.problem = obstacle(a);
    if a.updates.problem.is_some() || a.busy("update-install") {
        a.dialog = Some(Dialog::Update);
        return;
    }
    let Some(r) = a.updates.ready.take() else { return };
    a.spawn(&tr("job-update-files", "Installing the update"), "update-install", move |_| {
        // Checked again: the file may have waited here for hours.
        let done = verified(&r.download, &r.file).and_then(|()| replace(&r.method, &r.file));
        Box::new(move |a| match done {
            // A connection made in the last moment wins; the new version then starts next time.
            Ok(()) if a.machine.session().is_none() && !a.editor.is_dirty() => {
                a.updates.at_exit = Some(r.method.command(&r.file, a.file.as_deref()));
                a.quitting = true;
                a.ctx.send_viewport_cmd(egui::ViewportCommand::Close);
            }
            Ok(()) => a.updates.ready = Some(r),
            Err(e) => {
                a.updates.problem = Some(e);
                a.dialog = Some(Dialog::Update);
            }
        })
    });
}
// ----- interface
fn new_version(a: &App) -> Option<String> {
    match &a.updates.status {
        Some(Ok(UpdateStatus::Available { version, .. })) => Some(version.to_string()),
        _ => None,
    }
}
/// The button beside the menus.
pub fn notice(a: &mut App, ui: &mut Ui) {
    let Some(v) = new_version(a) else { return };
    let text = RichText::new(format!("{} {v}", tr("update-new", "New version"))).color(egui::Color32::WHITE);
    if ui.add(egui::Button::new(text).fill(theme::EMBER)).clicked() && a.dialog.is_none() {
        a.dialog = Some(Dialog::Update);
    }
}
pub fn details(a: &mut App, ui: &mut Ui) {
    let status = a.updates.status.clone();
    match status {
        Some(Ok(UpdateStatus::UpToDate)) => {
            ui.colored_label(theme::SAFE, tr("update-current", "You have the newest version."));
        }
        Some(Ok(UpdateStatus::Available { version, notes, notes_url, download, .. })) => {
            ui.strong(format!("{} {version}", tr("update-new", "New version")));
            ui.label(notes);
            ui.hyperlink_to(tr("update-page", "Open the page of this version"), notes_url.as_deref().unwrap_or(RELEASES));
            ui.add_space(6.0);
            match (download, Method::here()) {
                (None, _) => {
                    ui.label(tr("update-no-file", "There is no file for this system."));
                }
                (Some(_), None) => {
                    ui.label(tr("update-by-hand", "This copy was not installed with the setup program, so it cannot replace itself. Download the new version from its page."));
                }
                (Some(d), Some(m)) => {
                    ui.weak(format!("{:.0} MB", d.size as f64 / 1e6));
                    let free = a.machine.session().is_none();
                    let b = egui::Button::new(tr("update-install", "Install and restart"));
                    let why = tr("update-connected", "Disconnect the machine before installing the update.");
                    if a.busy("update-install") {
                        ui.horizontal(|ui| {
                            ui.spinner();
                            ui.label(tr("update-working", "Downloading and installing…"));
                        });
                    } else if ui.add_enabled(free, b).on_disabled_hover_text(why.clone()).clicked() {
                        if a.updates.ready.is_some() { a.guard(After::Restart) } else { install(a, d, m) }
                    } else if !free {
                        ui.weak(why);
                    }
                }
            }
        }
        Some(Err(e)) => {
            ui.colored_label(theme::DANGER, crate::messages::localize(&e));
        }
        None => {}
    }
    if let Some(e) = &a.updates.problem {
        ui.colored_label(theme::DANGER, crate::messages::localize(e));
    }
}
pub fn settings(a: &mut App, ui: &mut Ui) {
    ui.label(format!("{} {}", tr("version", "Version"), env!("CARGO_PKG_VERSION")));
    ui.checkbox(&mut a.prefs.general.automatic_updates, tr("update-daily", "Look for a new version once a day"));
    ui.weak(tr(
        "update-what",
        "Taglio asks GitHub for a small file and sends nothing about you or your work. It installs only what you confirm.",
    ));
    if ui.add_enabled(!a.busy("update"), egui::Button::new(tr("update-check", "Check now"))).clicked() {
        a.updates.problem = None;
        check(a, true);
    }
    details(a, ui);
}

#[cfg(test)]
mod tests {
    use super::*;
    fn touch(p: PathBuf) {
        std::fs::create_dir_all(p.parent().unwrap()).unwrap();
        std::fs::write(p, "x").unwrap();
    }
    #[test]
    fn only_installed_copies_replace_themselves() {
        let t = tempfile::tempdir().unwrap();
        let d = t.path();
        assert_eq!(Method::of(&d.join("w/taglio.exe"), "windows"), None);
        touch(d.join("w/unins000.exe"));
        assert_eq!(Method::of(&d.join("w/taglio.exe"), "windows"), Some(Method::Setup(d.join("w"))));
        assert_eq!(Method::of(&d.join("p/bin/taglio"), "linux"), None);
        touch(d.join("p/share/applications/taglio.desktop"));
        assert_eq!(Method::of(&d.join("p/bin/taglio"), "linux"), Some(Method::Prefix(d.join("p"))));
        let app = |s: &str| Method::of(&Path::new(s).join("Contents/MacOS/taglio"), "macos");
        assert_eq!(app("/Applications/Taglio.app"), Some(Method::Bundle("/Applications/Taglio.app".into())));
        assert_eq!(app("/Volumes/Taglio/Taglio.app"), None);
        assert_eq!(app("/private/var/folders/x/AppTranslocation/1/d/Taglio.app"), None);
        assert_eq!(Method::of(Path::new("/home/x/target/release/taglio"), "macos"), None);
    }
    #[test]
    fn the_project_opens_again() {
        let args = |m: Method, p: Option<&str>| -> Vec<String> {
            m.command(Path::new("s.exe"), p.map(Path::new)).get_args().map(|a| a.to_string_lossy().into_owned()).collect()
        };
        let a = args(Method::Setup("C:/My Apps/T".into()), Some("D:/a b.taglio"));
        assert!(a.contains(&"/DIR=C:/My Apps/T".into()) && a.contains(&"/project=D:/a b.taglio".into()));
        assert!(a.contains(&"/NOCLOSEAPPLICATIONS".into()));
        let a = args(Method::Prefix("/p".into()), Some("/a b"));
        assert!(Path::new(&a[2]) == Path::new("/p/bin/taglio") && a[3] == "/a b");
        assert!(!args(Method::Bundle("/T.app".into()), None).contains(&"--args".into()));
        assert_eq!(args(Method::Bundle("/T.app".into()), Some("/a b"))[2..], ["/usr/bin/open", "-n", "/T.app", "--args", "/a b"]);
    }
    #[test]
    fn other_windows_are_noticed() {
        let t = tempfile::tempdir().unwrap();
        let dirs = Dirs::rooted(t.path());
        let (mut a, mut b) = (Updates::default(), Updates::default());
        a.register(&dirs);
        assert!(a.only_window() && a.only_window());
        b.register(&dirs);
        assert!(!a.only_window() && !b.only_window());
        drop(b);
        assert!(a.only_window());
    }
    #[test]
    fn wrong_files_and_addresses_are_refused() {
        let t = tempfile::tempdir().unwrap();
        let f = t.path().join("f");
        std::fs::write(&f, "abc").unwrap();
        let sha = "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad";
        let mut d = Download { os: "".into(), arch: "".into(), url: "http://example.org".into(), size: 3, sha256: sha.into() };
        assert!(verified(&d, &f).is_ok() && curl(&d.url, 1).is_err());
        d.sha256 = "00".repeat(32);
        assert!(verified(&d, &f).is_err());
        assert!(updates::public_key(KEY).is_some());
        assert!(judge(b"{}", &[0; 64]).is_err());
    }
}
