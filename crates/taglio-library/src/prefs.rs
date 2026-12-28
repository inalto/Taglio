//! Preferences, devices, window layouts and image presets, with sections and backups.
use crate::materials::free_name;
use crate::store::{self, Loaded, Stored};
use crate::{LibraryError, Result, Time};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use taglio_document::device::DeviceProfile;
use taglio_document::{DeviceId, ImageSettings};
use taglio_geometry::units::{LengthUnit, SpeedUnit};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
pub enum Theme {
    #[default]
    System,
    Light,
    Dark,
    HighContrast,
}
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct General {
    pub units: LengthUnit,
    pub speed_units: SpeedUnit,
    /// Locale code, or `None` for the language of the system.
    pub language: Option<String>,
    pub beginner_mode: bool,
    /// Look for a new version once a day; it is only installed when the user says so.
    pub automatic_updates: bool,
    /// Another address for the update manifest than the built-in one. The signature must still match.
    pub update_url: Option<String>,
    /// Lets other programs on this computer send files to Taglio.
    pub integration_bridge: bool,
}
impl Default for General {
    fn default() -> Self {
        Self {
            units: Default::default(),
            speed_units: Default::default(),
            language: None,
            beginner_mode: true,
            automatic_updates: true,
            update_url: None,
            integration_bridge: false,
        }
    }
}
/// Colours are sRGB; the theme decides where a colour is `None`.
#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct Colours {
    pub canvas: Option<[u8; 3]>,
    pub workspace: Option<[u8; 3]>,
    pub grid: Option<[u8; 3]>,
    pub guides: Option<[u8; 3]>,
    pub selection: Option<[u8; 3]>,
    pub travel_moves: Option<[u8; 3]>,
}
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Appearance {
    pub theme: Theme,
    /// 0.5 to 4
    pub ui_scale: f64,
    pub colours: Colours,
}
impl Default for Appearance {
    fn default() -> Self {
        Self { theme: Theme::System, ui_scale: 1.0, colours: Default::default() }
    }
}
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Autosave {
    pub enabled: bool,
    /// 10 to 3600 seconds.
    pub interval_s: u32,
    /// Autosaved versions kept per project, at least 1.
    pub keep: u32,
}
impl Default for Autosave {
    fn default() -> Self {
        Self { enabled: true, interval_s: 120, keep: 10 }
    }
}
/// Start folders of the file dialogs; `None` means the last one used.
#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct Paths {
    pub projects: Option<PathBuf>,
    pub imports: Option<PathBuf>,
    pub exports: Option<PathBuf>,
    pub job_files: Option<PathBuf>,
    /// Extra folders with fonts.
    pub fonts: Vec<PathBuf>,
    /// Art libraries opened at start.
    pub art_libraries: Vec<PathBuf>,
}
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Editing {
    pub snap_to_grid: bool,
    pub snap_to_objects: bool,
    pub snap_to_guides: bool,
    /// Screen distance in points at which snapping starts.
    pub snap_distance: f64,
    pub grid_spacing: f64,
    pub nudge: f64,
    pub nudge_large: f64,
    /// Largest deviation in millimetres when curves are shown or converted to lines.
    pub curve_tolerance: f64,
}
impl Default for Editing {
    fn default() -> Self {
        Self {
            snap_to_grid: true,
            snap_to_objects: true,
            snap_to_guides: true,
            snap_distance: 8.0,
            grid_spacing: 10.0,
            nudge: 1.0,
            nudge_large: 10.0,
            curve_tolerance: 0.02,
        }
    }
}
/// Questions before something irreversible or dangerous. All on by default.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Confirmations {
    pub start_job: bool,
    pub job_outside_workspace: bool,
    pub delete_operation: bool,
    pub delete_library_item: bool,
    pub write_machine_settings: bool,
    pub close_unsaved: bool,
}
impl Default for Confirmations {
    fn default() -> Self {
        Self {
            start_job: true,
            job_outside_workspace: true,
            delete_operation: true,
            delete_library_item: true,
            write_machine_settings: true,
            close_unsaved: true,
        }
    }
}
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct RecentFile {
    pub path: PathBuf,
    pub opened: Time,
    #[serde(default)]
    pub pinned: bool,
}
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct RecentFiles {
    /// Pinned files do not count.
    pub limit: usize,
    files: Vec<RecentFile>,
}
impl Default for RecentFiles {
    fn default() -> Self {
        Self { limit: 15, files: vec![] }
    }
}
impl RecentFiles {
    /// Newest first.
    pub fn files(&self) -> &[RecentFile] {
        &self.files
    }
    pub fn add(&mut self, path: &Path, now: Time) {
        let pinned = self.files.iter().any(|f| f.path == path && f.pinned);
        self.files.retain(|f| f.path != path);
        self.files.insert(0, RecentFile { path: path.to_owned(), opened: now, pinned });
        self.shorten();
    }
    pub fn set_limit(&mut self, limit: usize) {
        self.limit = limit;
        self.shorten();
    }
    fn shorten(&mut self) {
        let mut left = self.limit;
        self.files.retain(|f| {
            let keep = f.pinned || left > 0;
            left -= usize::from(!f.pinned && left > 0);
            keep
        });
    }
    pub fn set_pinned(&mut self, path: &Path, pinned: bool) {
        self.files.iter_mut().filter(|f| f.path == path).for_each(|f| f.pinned = pinned);
        self.shorten();
    }
    pub fn remove(&mut self, path: &Path) {
        self.files.retain(|f| f.path != path);
    }
    pub fn clear(&mut self) {
        self.files.retain(|f| f.pinned);
    }
    /// Files that cannot be found now. They stay listed, since a drive may just be unplugged.
    pub fn missing(&self) -> Vec<&Path> {
        self.files.iter().map(|f| f.path.as_path()).filter(|p| !p.exists()).collect()
    }
    pub fn remove_missing(&mut self) -> usize {
        let n = self.files.len();
        self.files.retain(|f| f.path.exists());
        n - self.files.len()
    }
}

#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct Preferences {
    pub general: General,
    pub appearance: Appearance,
    pub autosave: Autosave,
    pub paths: Paths,
    pub recent: RecentFiles,
    pub editing: Editing,
    pub confirmations: Confirmations,
    pub devices: Vec<DeviceProfile>,
    pub selected_device: Option<DeviceId>,
    /// Written and read by the user interface only.
    pub layouts: BTreeMap<String, Value>,
    /// Owned by the device crate.
    pub gcode_profiles: BTreeMap<String, Value>,
    pub image_presets: BTreeMap<String, ImageSettings>,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
pub enum Section {
    General,
    Appearance,
    Autosave,
    Paths,
    Recent,
    Editing,
    Confirmations,
    Devices,
    Layouts,
    GcodeProfiles,
    ImagePresets,
}
impl Section {
    pub const ALL: [Self; 11] = [
        Self::General,
        Self::Appearance,
        Self::Autosave,
        Self::Paths,
        Self::Recent,
        Self::Editing,
        Self::Confirmations,
        Self::Devices,
        Self::Layouts,
        Self::GcodeProfiles,
        Self::ImagePresets,
    ];
}
impl Stored for Preferences {
    const FORMAT: &'static str = "taglio-preferences";
    const VERSION: u32 = 1;
    /// Version 0 was a flat object without sections:
    /// `units: "mm" | "inch"`, `dark: bool`, `language`, `autosave_minutes`, `recent: [path]`, `devices`.
    fn migrate(from: u32, old: Value) -> std::result::Result<Value, String> {
        if from != 0 {
            return Err(format!("version {from} is not supported"));
        }
        let Value::Object(mut o) = old else { return Err("the preferences are not an object".into()) };
        let mut take = |k: &str| o.remove(k).filter(|v| !v.is_null());
        let mut new = serde_json::json!({ "general": {}, "appearance": {}, "autosave": {}, "recent": {} });
        if let Some(u) = take("units") {
            let inch = u == "inch";
            new["general"]["units"] = if inch { "Inches" } else { "Millimetres" }.into();
            new["general"]["speed_units"] = if inch { "InchPerMin" } else { "MmPerSec" }.into();
        }
        if let Some(l) = take("language") {
            new["general"]["language"] = l;
        }
        if let Some(d) = take("dark") {
            new["appearance"]["theme"] = if d == true { "Dark" } else { "Light" }.into();
        }
        if let Some(m) = take("autosave_minutes").and_then(|m| m.as_f64()) {
            // Zero switched autosave off.
            new["autosave"]["enabled"] = (m > 0.0).into();
            if m > 0.0 {
                new["autosave"]["interval_s"] = ((m * 60.0).clamp(10.0, 3600.0) as u32).into();
            }
        }
        if let Some(Value::Array(r)) = take("recent") {
            let file = |p| serde_json::json!({ "path": p, "opened": "1970-01-01T00:00:00Z" });
            new["recent"]["files"] = r.into_iter().map(file).collect();
        }
        if let Some(d) = take("devices") {
            new["devices"] = d;
        }
        Ok(new)
    }
    fn check(&mut self) -> Vec<String> {
        let mut w = vec![];
        let mut fix = |ok: bool, what: &str| {
            if !ok {
                w.push(format!("{what} was out of range and has been reset"));
            }
            !ok
        };
        let (a, d) = (&mut self.appearance, Appearance::default());
        if fix((0.5..=4.0).contains(&a.ui_scale), "the interface scale") {
            a.ui_scale = d.ui_scale;
        }
        let (a, d) = (&mut self.autosave, Autosave::default());
        if fix((10..=3600).contains(&a.interval_s), "the autosave interval") {
            a.interval_s = d.interval_s;
        }
        if fix((1..=1000).contains(&a.keep), "the number of autosaved versions") {
            a.keep = d.keep;
        }
        let (e, d) = (&mut self.editing, Editing::default());
        for (v, default, range, what) in [
            (&mut e.curve_tolerance, d.curve_tolerance, 0.0001..=1.0, "the curve quality"),
            (&mut e.grid_spacing, d.grid_spacing, 0.01..=1000.0, "the grid spacing"),
            (&mut e.snap_distance, d.snap_distance, 0.0..=100.0, "the snapping distance"),
            (&mut e.nudge, d.nudge, 0.001..=1000.0, "the nudge distance"),
            (&mut e.nudge_large, d.nudge_large, 0.001..=1000.0, "the large nudge distance"),
        ] {
            if fix(range.contains(v), what) {
                *v = default;
            }
        }
        let mut seen = std::collections::BTreeSet::new();
        for d in &mut self.devices {
            if fix(seen.insert(d.id), &format!("the identifier of the device '{}'", d.name)) {
                d.id = DeviceId::new();
                seen.insert(d.id);
            }
        }
        if self.selected_device.is_some_and(|s| !seen.contains(&s)) {
            self.selected_device = None;
            w.push("the selected device no longer exists".into());
        }
        self.recent.shorten();
        w
    }
}
impl Preferences {
    /// Defaults when there is no file; the previous version when it is damaged.
    pub fn load(path: &Path) -> Result<Loaded<Self>> {
        store::load_or_default(path)
    }
    pub fn save(&self, path: &Path) -> Result<()> {
        store::save(path, self)
    }
    pub fn export(&self, path: &Path) -> Result<()> {
        store::write_atomic(path, &store::encode(self)?, store::Previous::Discard)
    }
    pub fn import(path: &Path) -> Result<Loaded<Self>> {
        store::load(path)?.ok_or_else(|| LibraryError::NotFound(format!("'{}'", path.display())))
    }
    pub fn reset(&mut self, s: Section) {
        self.copy_section(s, &Self::default());
    }
    /// Takes one section from another set of preferences.
    pub fn copy_section(&mut self, s: Section, from: &Self) {
        macro_rules! copy { ($($v:ident => $f:ident),*) => { match s { $(Section::$v => self.$f = from.$f.clone(),)* Section::Devices => {
            self.devices = from.devices.clone();
            self.selected_device = from.selected_device;
        } } } }
        copy!(General => general, Appearance => appearance, Autosave => autosave, Paths => paths, Recent => recent, Editing => editing,
            Confirmations => confirmations, Layouts => layouts, GcodeProfiles => gcode_profiles, ImagePresets => image_presets);
    }

    // ------------------------------------------------------------ devices

    pub fn device(&self, id: DeviceId) -> Option<&DeviceProfile> {
        self.devices.iter().find(|d| d.id == id)
    }
    pub fn selected(&self) -> Option<&DeviceProfile> {
        self.device(self.selected_device?)
    }
    pub fn select_device(&mut self, id: DeviceId) -> Result<()> {
        self.device(id).ok_or_else(no_device)?;
        self.selected_device = Some(id);
        Ok(())
    }
    /// Adds or replaces the device with the same id. The first device is selected.
    pub fn put_device(&mut self, d: DeviceProfile) -> Result<()> {
        if d.name.trim().is_empty() {
            return Err(LibraryError::Invalid("the device needs a name".into()));
        }
        if self.devices.iter().any(|x| x.id != d.id && x.name == d.name) {
            return Err(LibraryError::Duplicate(format!("the device '{}'", d.name)));
        }
        if ![d.width, d.height].iter().all(|v| v.is_finite() && *v > 0.0) {
            return Err(LibraryError::Invalid("the working area must be greater than zero".into()));
        }
        self.selected_device.get_or_insert(d.id);
        match self.devices.iter_mut().find(|x| x.id == d.id) {
            Some(x) => *x = d,
            None => self.devices.push(d),
        }
        Ok(())
    }
    pub fn duplicate_device(&mut self, id: DeviceId) -> Result<DeviceId> {
        let mut d = self.device(id).ok_or_else(no_device)?.clone();
        d.id = DeviceId::new();
        d.name = free_name(&d.name, |n| self.devices.iter().any(|x| x.name == n));
        let new = d.id;
        self.devices.push(d);
        Ok(new)
    }
    pub fn remove_device(&mut self, id: DeviceId) -> Result<DeviceProfile> {
        let i = self.devices.iter().position(|d| d.id == id).ok_or_else(no_device)?;
        if self.selected_device == Some(id) {
            self.selected_device = None;
        }
        Ok(self.devices.remove(i))
    }
}
fn no_device() -> LibraryError {
    LibraryError::NotFound("the device".into())
}

/// Dated copies of the preferences.
#[derive(Debug, Clone)]
pub struct PreferenceBackups {
    pub dir: PathBuf,
    /// Older copies are deleted after a new one was written.
    pub keep: usize,
}
#[derive(Debug, Clone, PartialEq)]
pub struct PreferenceBackup {
    pub path: PathBuf,
    pub taken: Time,
}
impl PreferenceBackups {
    pub fn new(dir: impl Into<PathBuf>, keep: usize) -> Self {
        Self { dir: dir.into(), keep }
    }
    pub fn create(&self, p: &Preferences, now: Time) -> Result<PreferenceBackup> {
        let path = store::stamped_path(&self.dir, now);
        store::write_atomic(&path, &store::encode(p)?, store::Previous::Discard)?;
        for old in self.list()?.iter().skip(self.keep.max(1)).filter(|b| b.path != path) {
            store::remove_file(&old.path)?;
        }
        Ok(PreferenceBackup { path, taken: now })
    }
    /// Newest first.
    pub fn list(&self) -> Result<Vec<PreferenceBackup>> {
        Ok(store::stamped_files(&self.dir)?.into_iter().map(|(path, taken)| PreferenceBackup { path, taken }).collect())
    }
    /// Saves `current` as a further backup, then returns the old preferences.
    pub fn restore(&self, b: &PreferenceBackup, current: &Preferences, now: Time) -> Result<Loaded<Preferences>> {
        // Read first: making the new backup may push this one out.
        let old = Preferences::import(&b.path)?;
        self.create(current, now)?;
        Ok(old)
    }
    pub fn delete(&self, b: &PreferenceBackup) -> Result<()> {
        store::remove_file(&b.path)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use chrono::{Duration, TimeZone, Utc};
    fn t(s: i64) -> Time {
        Utc.timestamp_opt(1_790_000_000 + s, 0).unwrap()
    }
    #[test]
    fn defaults_are_safe() {
        let p = Preferences::default();
        assert!(p.general.automatic_updates && p.general.update_url.is_none());
        assert!(p.confirmations.start_job && p.autosave.enabled);
        // An empty object means defaults for everything.
        let l = store::decode::<Preferences>(br#"{"format":"taglio-preferences","version":1,"data":{}}"#, "t").unwrap();
        assert_eq!(l, Loaded { value: p, warnings: vec![] });
    }
    #[test]
    fn migrates_version_0() {
        let v0 = br#"{"format":"taglio-preferences","version":0,"data":{"units":"inch","dark":true,"language":"it",
            "autosave_minutes":5,"recent":["/a.taglio","/b.taglio"],"devices":[{"id":"00000000-0000-0000-0000-000000000001","name":"K40"}]}}"#;
        let l = store::decode::<Preferences>(v0, "t").unwrap();
        let p = l.value;
        assert_eq!((p.general.units, p.general.speed_units), (LengthUnit::Inches, SpeedUnit::InchPerMin));
        assert_eq!((p.general.language.as_deref(), p.appearance.theme), (Some("it"), Theme::Dark));
        assert_eq!((p.autosave.enabled, p.autosave.interval_s), (true, 300));
        assert_eq!(p.recent.files().iter().map(|f| f.path.to_str().unwrap()).collect::<Vec<_>>(), ["/a.taglio", "/b.taglio"]);
        assert_eq!((p.devices[0].name.as_str(), p.devices[0].width, l.warnings.len()), ("K40", 400.0, 1));
        let off = br#"{"format":"taglio-preferences","version":0,"data":{"autosave_minutes":0,"units":null}}"#;
        assert!(!store::decode::<Preferences>(off, "t").unwrap().value.autosave.enabled);
        assert!(store::decode::<Preferences>(br#"{"format":"taglio-preferences","version":0,"data":[]}"#, "t").is_err());
    }
    #[test]
    fn out_of_range_values_are_reported() {
        let mut p = Preferences::default();
        p.appearance.ui_scale = 90.0;
        p.autosave.interval_s = 0;
        p.editing.curve_tolerance = -1.0;
        p.selected_device = Some(DeviceId::new());
        p.devices = vec![DeviceProfile::default(); 2];
        assert_eq!(p.check().len(), 5);
        assert_eq!(p.check().len(), 0);
        assert_ne!(p.devices[0].id, p.devices[1].id);
    }
    #[test]
    fn recent_files() {
        let d = tempfile::tempdir().unwrap();
        let real = d.path().join("real");
        std::fs::write(&real, "").unwrap();
        let mut r = RecentFiles::default();
        r.set_limit(3);
        for i in 0..5 {
            r.add(Path::new(&format!("/gone{i}")), t(i));
        }
        r.set_pinned(Path::new("/gone2"), true);
        r.add(&real, t(9));
        r.add(Path::new("/gone4"), t(10));
        let names: Vec<_> = r.files().iter().map(|f| f.path.clone()).collect();
        assert_eq!(names, [PathBuf::from("/gone4"), real.clone(), "/gone3".into(), "/gone2".into()]);
        assert_eq!(r.missing().len(), 3);
        assert_eq!((r.remove_missing(), r.files().len()), (3, 1));
        r.clear();
        assert!(r.files().is_empty());
    }
    #[test]
    fn devices() {
        let mut p = Preferences::default();
        let d = DeviceProfile { name: "Laser".into(), ..Default::default() };
        p.put_device(d.clone()).unwrap();
        assert_eq!(p.selected().unwrap().id, d.id);
        assert!(p.put_device(DeviceProfile { name: "Laser".into(), ..Default::default() }).is_err());
        assert!(p.put_device(DeviceProfile { width: 0.0, ..d.clone() }).is_err());
        let c = p.duplicate_device(d.id).unwrap();
        assert_eq!(p.device(c).unwrap().name, "Laser (2)");
        p.select_device(c).unwrap();
        p.remove_device(c).unwrap();
        assert!(p.selected().is_none() && p.select_device(c).is_err() && p.remove_device(c).is_err());
    }
    #[test]
    fn sections_and_files() {
        let mut p = Preferences::default();
        p.appearance.ui_scale = 2.0;
        p.layouts.insert("Wide".into(), serde_json::json!({"any": [1, "thing"]}));
        p.image_presets.insert("Photo".into(), ImageSettings::default());
        p.put_device(DeviceProfile::default()).unwrap();
        let d = tempfile::tempdir().unwrap();
        let f = d.path().join("p.json");
        p.export(&f).unwrap();
        assert_eq!(Preferences::import(&f).unwrap().value, p);
        assert!(Preferences::import(&d.path().join("none")).is_err());
        p.reset(Section::Appearance);
        assert_eq!((p.appearance.ui_scale, p.layouts.len()), (1.0, 1));
        Section::ALL.into_iter().for_each(|s| p.reset(s));
        assert_eq!(p, Preferences::default());
    }
    #[test]
    fn backups() {
        let d = tempfile::tempdir().unwrap();
        let b = PreferenceBackups::new(d.path().join("b"), 3);
        assert!(b.list().unwrap().is_empty());
        let mut p = Preferences::default();
        for i in 0..5 {
            p.autosave.keep = i + 1;
            b.create(&p, t(0) + Duration::milliseconds(i64::from(i / 2))).unwrap();
        }
        let l = b.list().unwrap();
        let kept: Vec<_> = l.iter().map(|x| Preferences::import(&x.path).unwrap().value.autosave.keep).collect();
        assert_eq!(kept, [5, 4, 3], "same-millisecond copies do not overwrite each other");
        let old = b.restore(&l[2], &p, t(60)).unwrap();
        assert_eq!((old.value.autosave.keep, b.list().unwrap().len()), (3, 3));
        assert_eq!(b.list().unwrap()[0].taken, t(60));
        b.delete(&b.list().unwrap()[0]).unwrap();
        assert_eq!(b.list().unwrap().len(), 2);
    }
}
