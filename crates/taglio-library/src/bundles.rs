//! `.taglio-bundle`: chosen devices, libraries and settings in one file, to set up another computer
//! or a whole workshop. The content is shown before anything is applied.
use crate::art::ArtLibrary;
use crate::hotkeys::Overrides;
use crate::materials::{MaterialLibrary, Merge, Resolution, free_name};
use crate::prefs::{Preferences, Section};
use crate::store::{self, Loaded, Previous, Stored};
use crate::{LibraryError, Result, Time, zipio};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;
use taglio_document::device::DeviceProfile;
use taglio_document::{DeviceId, ImageSettings};

pub const EXTENSION: &str = "taglio-bundle";

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
pub enum BundleSection {
    Devices,
    Materials,
    Art,
    /// General, appearance, autosave, editing, confirmations and window layouts.
    Preferences,
    Hotkeys,
    ImagePresets,
    GcodeProfiles,
}
/// The preference sections that travel. Folders, recent files and the selected device do not.
const SHARED: [Section; 6] =
    [Section::General, Section::Appearance, Section::Autosave, Section::Editing, Section::Confirmations, Section::Layouts];

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct BundleManifest {
    pub created: Time,
    pub app_version: String,
    #[serde(default)]
    pub description: String,
    pub sections: BTreeSet<BundleSection>,
}
impl Stored for BundleManifest {
    const FORMAT: &'static str = "taglio-bundle";
    const VERSION: u32 = 1;
}
/// Fill in what should be exported; empty and `None` parts are left out.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct Bundle {
    pub devices: Vec<DeviceProfile>,
    pub materials: Option<MaterialLibrary>,
    /// Name without extension and the `.taglio-art` file.
    pub art: BTreeMap<String, Vec<u8>>,
    pub preferences: Option<Preferences>,
    pub hotkeys: Option<Overrides>,
    pub image_presets: BTreeMap<String, ImageSettings>,
    pub gcode_profiles: BTreeMap<String, Value>,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum EntryState {
    New,
    /// Already there with the same content.
    Same,
    /// There with other content: the resolution of the section decides.
    Conflict,
}
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PreviewEntry {
    pub section: BundleSection,
    pub name: String,
    pub state: EntryState,
}
/// What a bundle is applied to. Save the parts after a successful [`Bundle::apply`].
pub struct Target<'a> {
    pub preferences: &'a mut Preferences,
    pub materials: &'a mut MaterialLibrary,
    pub hotkeys: &'a mut Overrides,
    pub art_dir: &'a Path,
}

fn scrub(p: &Preferences) -> Preferences {
    let mut out = Preferences::default();
    SHARED.into_iter().for_each(|s| out.copy_section(s, p));
    // Someone else's bundle must not open this computer or decide where it looks for updates.
    out.general.integration_bridge = false;
    out.general.automatic_updates = Preferences::default().general.automatic_updates;
    out.general.update_url = None;
    out
}
/// A name that is valid as a file on every system.
fn file_name(name: &str) -> String {
    let s: String = name.chars().map(|c| if c.is_alphanumeric() || " _-.".contains(c) { c } else { '_' }).take(100).collect();
    let s = s.trim_matches([' ', '.']);
    let stem = s.split('.').next().unwrap_or(s).to_ascii_uppercase();
    let device = ["CON", "PRN", "AUX", "NUL"].contains(&&*stem)
        || (stem.len() == 4 && (stem.starts_with("COM") || stem.starts_with("LPT")) && stem.ends_with(|c: char| c.is_ascii_digit()));
    if s.is_empty() || device { format!("art_{s}") } else { s.to_owned() }
}
fn compare<T: PartialEq>(mine: Option<&T>, theirs: &T) -> EntryState {
    match mine {
        None => EntryState::New,
        Some(m) if m == theirs => EntryState::Same,
        Some(_) => EntryState::Conflict,
    }
}
fn same_device<'a>(p: &'a Preferences, d: &DeviceProfile) -> Option<&'a DeviceProfile> {
    p.device(d.id).or_else(|| p.devices.iter().find(|x| x.name == d.name))
}

impl Bundle {
    pub fn sections(&self) -> BTreeSet<BundleSection> {
        use BundleSection::*;
        let all = [
            (Devices, !self.devices.is_empty()),
            (Materials, self.materials.is_some()),
            (Art, !self.art.is_empty()),
            (Preferences, self.preferences.is_some()),
            (Hotkeys, self.hotkeys.is_some()),
            (ImagePresets, !self.image_presets.is_empty()),
            (GcodeProfiles, !self.gcode_profiles.is_empty()),
        ];
        all.into_iter().filter(|s| s.1).map(|s| s.0).collect()
    }
    /// Passwords inside device addresses would be given away; warn before writing.
    pub fn warnings(&self) -> Vec<String> {
        use taglio_document::device::Connection::Http;
        let secret = |d: &&DeviceProfile| matches!(&d.connection, Http { url } if url.split('/').nth(2).is_some_and(|h| h.contains('@')));
        self.devices.iter().filter(secret).map(|d| format!("the address of '{}' contains a password", d.name)).collect()
    }
    pub fn to_bytes(&self, app_version: &str, description: &str, now: Time) -> Result<Vec<u8>> {
        let sections = self.sections();
        if sections.is_empty() {
            return Err(LibraryError::Invalid("select something to put into the bundle".into()));
        }
        let manifest = BundleManifest { created: now, app_version: app_version.into(), description: description.into(), sections };
        // Devices and presets share the preferences format, and so its migrations.
        let mut settings = self.preferences.as_ref().map(scrub).unwrap_or_default();
        settings.devices = self.devices.clone();
        settings.image_presets = self.image_presets.clone();
        settings.gcode_profiles = self.gcode_profiles.clone();
        let mut files =
            vec![("manifest.json".to_owned(), store::encode(&manifest)?), ("settings.json".to_owned(), store::encode(&settings)?)];
        if let Some(m) = &self.materials {
            files.push(("materials.json".into(), store::encode(m)?));
        }
        if let Some(h) = &self.hotkeys {
            files.push(("hotkeys.json".into(), store::encode(h)?));
        }
        for (name, bytes) in &self.art {
            ArtLibrary::from_bytes(bytes, name)?;
            files.push((format!("art/{}.taglio-art", file_name(name)), bytes.clone()));
        }
        zipio::pack(files.iter().map(|(k, v)| (k.clone(), &v[..])))
    }
    pub fn write(&self, path: &Path, app_version: &str, description: &str, now: Time) -> Result<()> {
        store::write_atomic(path, &self.to_bytes(app_version, description, now)?, Previous::Discard)
    }
    pub fn from_bytes(bytes: &[u8], what: &str) -> Result<Loaded<(BundleManifest, Self)>> {
        use BundleSection as S;
        let files = zipio::unpack(bytes, what)?;
        let need = |n: &str| files.get(n).ok_or_else(|| LibraryError::corrupt(what, format!("{n} is missing")));
        let Loaded { value: manifest, mut warnings } = store::decode::<BundleManifest>(need("manifest.json")?, what)?;
        let has = |s: S| manifest.sections.contains(&s);
        let settings = store::decode::<Preferences>(need("settings.json")?, what)?;
        warnings.extend(settings.warnings);
        let s = settings.value;
        let mut b = Self { preferences: has(S::Preferences).then(|| scrub(&s)), ..Self::default() };
        if has(S::Devices) {
            b.devices = s.devices;
        }
        if has(S::ImagePresets) {
            b.image_presets = s.image_presets;
        }
        if has(S::GcodeProfiles) {
            b.gcode_profiles = s.gcode_profiles;
        }
        if has(S::Materials) {
            let m = store::decode::<MaterialLibrary>(need("materials.json")?, what)?;
            warnings.extend(m.warnings);
            b.materials = Some(m.value);
        }
        if has(S::Hotkeys) {
            b.hotkeys = Some(store::decode::<Overrides>(need("hotkeys.json")?, what)?.value);
        }
        if has(S::Art) {
            for (k, v) in &files {
                let Some(name) = k.strip_prefix("art/").and_then(|n| n.strip_suffix(".taglio-art")) else { continue };
                warnings.extend(ArtLibrary::from_bytes(v, name)?.warnings);
                b.art.insert(file_name(name), v.clone());
            }
        }
        Ok(Loaded { value: (manifest, b), warnings })
    }
    pub fn read(path: &Path) -> Result<Loaded<(BundleManifest, Self)>> {
        Self::from_bytes(&store::read_limited(path, zipio::MAX_TOTAL)?, &path.display().to_string())
    }

    /// Everything the bundle contains compared with this computer. Changes nothing.
    pub fn preview(&self, t: &Target<'_>) -> Vec<PreviewEntry> {
        let mut out = vec![];
        let mut put = |section, name: &str, state| out.push(PreviewEntry { section, name: name.into(), state });
        for d in &self.devices {
            put(BundleSection::Devices, &d.name, compare(same_device(t.preferences, d), d));
        }
        if let Some(m) = &self.materials {
            let g = Merge::new(None, t.materials.clone(), m.clone());
            let has = |names: &BTreeSet<String>, n: &str| names.contains(n);
            let mut clash = BTreeSet::new();
            for c in &g.conflicts {
                use crate::materials::ConflictItem::{Material, Preset};
                match &c.item {
                    Material { theirs: Some(i), .. } => clash.insert(i.name.clone()),
                    Preset { theirs: Some(p), .. } => clash.insert(p.id.to_string()),
                    _ => false,
                };
            }
            for x in &m.materials {
                let known = t
                    .materials
                    .materials
                    .iter()
                    .any(|y| y.id == x.id || (y.info.name == x.info.name && y.info.thickness == x.info.thickness));
                let state = |clash, known| {
                    if clash {
                        EntryState::Conflict
                    } else if known {
                        EntryState::Same
                    } else {
                        EntryState::New
                    }
                };
                put(BundleSection::Materials, &x.info.name, state(has(&clash, &x.info.name), known));
                for p in &x.presets {
                    let known = t.materials.presets().any(|(y, q)| {
                        q.id == p.id || (q.name == p.name && y.info.name == x.info.name && y.info.thickness == x.info.thickness)
                    });
                    put(BundleSection::Materials, &format!("{} / {}", x.info.name, p.name), state(has(&clash, &p.id.to_string()), known));
                }
            }
        }
        for (n, v) in &self.art {
            let mine = std::fs::read(t.art_dir.join(format!("{n}.taglio-art"))).ok();
            put(BundleSection::Art, n, compare(mine.as_ref(), v));
        }
        if let Some(p) = &self.preferences {
            put(BundleSection::Preferences, "Preferences", compare(Some(&scrub(t.preferences)), p));
        }
        for (id, keys) in self.hotkeys.iter().flat_map(|h| &h.0) {
            put(BundleSection::Hotkeys, id, compare(t.hotkeys.0.get(id), keys));
        }
        for (n, v) in &self.image_presets {
            put(BundleSection::ImagePresets, n, compare(t.preferences.image_presets.get(n), v));
        }
        for (n, v) in &self.gcode_profiles {
            put(BundleSection::GcodeProfiles, n, compare(t.preferences.gcode_profiles.get(n), v));
        }
        out
    }
    /// Applies the listed sections; new entries are always added and the resolution decides about
    /// conflicts. Nothing changes on error, except that art files may already have been written.
    ///
    /// `KeepBoth` adds theirs under a free name (`Name (2)`). It is refused for the preferences,
    /// and for hotkeys it only adds commands without an own shortcut. For single decisions about
    /// materials use [`Merge`] with [`Bundle::materials`] instead. Returns the changed entries.
    pub fn apply(&self, t: &mut Target<'_>, sections: &BTreeMap<BundleSection, Resolution>) -> Result<Vec<PreviewEntry>> {
        use BundleSection as S;
        use Resolution::*;
        let changed = self.preview(t).into_iter().filter(|e| match sections.get(&e.section) {
            Some(KeepMine) => e.state == EntryState::New,
            // Own shortcuts win, so a clash changes nothing.
            Some(KeepBoth) if e.section == S::Hotkeys => e.state == EntryState::New,
            Some(_) => e.state != EntryState::Same,
            None => false,
        });
        let changed: Vec<_> = changed.collect();
        let (mut prefs, mut materials, mut hotkeys) = (t.preferences.clone(), t.materials.clone(), t.hotkeys.clone());
        for (&section, &r) in sections {
            match section {
                S::Devices => self.devices.iter().for_each(|d| put_device(&mut prefs, d, r)),
                S::Materials => {
                    if let Some(m) = &self.materials {
                        materials = Merge::new(None, materials, m.clone()).apply_all(r)?;
                    }
                }
                S::Preferences => match (&self.preferences, r) {
                    (Some(p), TakeTheirs) => {
                        let own = prefs.general.clone();
                        SHARED.into_iter().for_each(|s| prefs.copy_section(s, p));
                        prefs.general.automatic_updates = own.automatic_updates;
                        prefs.general.update_url = own.update_url;
                        prefs.general.integration_bridge = own.integration_bridge;
                    }
                    (Some(_), KeepBoth) => {
                        return Err(LibraryError::Invalid("the preferences can only be replaced or kept, not both".into()));
                    }
                    _ => {}
                },
                S::Hotkeys => {
                    for (id, keys) in self.hotkeys.iter().flat_map(|h| &h.0) {
                        if r == TakeTheirs || !hotkeys.0.contains_key(id) {
                            hotkeys.0.insert(id.clone(), keys.clone());
                        }
                    }
                }
                S::ImagePresets => put_named(&mut prefs.image_presets, &self.image_presets, r),
                S::GcodeProfiles => put_named(&mut prefs.gcode_profiles, &self.gcode_profiles, r),
                S::Art => {}
            }
        }
        if let Some(&r) = sections.get(&S::Art) {
            for (n, v) in &self.art {
                let path = |n: &str| t.art_dir.join(format!("{n}.taglio-art"));
                let exists = path(n).exists();
                if std::fs::read(path(n)).is_ok_and(|m| m == *v) || (exists && r == KeepMine) {
                    continue;
                }
                let name = if r == KeepBoth { free_name(n, |n| path(n).exists()) } else { n.clone() };
                store::write_atomic(&path(&name), v, Previous::Keep)?;
            }
        }
        (*t.preferences, *t.materials, *t.hotkeys) = (prefs, materials, hotkeys);
        Ok(changed)
    }
}
fn put_device(p: &mut Preferences, d: &DeviceProfile, r: Resolution) {
    let Some(mine) = same_device(p, d).map(|m| m.id) else { return p.devices.push(d.clone()) };
    if p.devices.contains(d) {
        return;
    }
    match r {
        Resolution::KeepMine => {}
        Resolution::TakeTheirs => {
            // The own identity stays, since projects and calibrations refer to it.
            if let Some(m) = p.devices.iter_mut().find(|m| m.id == mine) {
                *m = DeviceProfile { id: mine, ..d.clone() };
            }
        }
        Resolution::KeepBoth => {
            let name = free_name(&d.name, |n| p.devices.iter().any(|x| x.name == n));
            p.devices.push(DeviceProfile { id: DeviceId::new(), name, ..d.clone() });
        }
    }
}
fn put_named<T: Clone + PartialEq>(mine: &mut BTreeMap<String, T>, theirs: &BTreeMap<String, T>, r: Resolution) {
    for (n, v) in theirs {
        let clash = mine.get(n).is_some_and(|m| m != v);
        if clash && r == Resolution::KeepMine {
            continue;
        }
        let name = if clash && r == Resolution::KeepBoth { free_name(n, |n| mine.contains_key(n)) } else { n.clone() };
        mine.insert(name, v.clone());
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::materials::{MaterialInfo, Preset};
    use taglio_document::{ProcessMode, ProcessSettings, Project, Shape, ShapeKind};
    fn now() -> Time {
        chrono::DateTime::from_timestamp(0, 0).unwrap()
    }
    fn full() -> Bundle {
        let mut m = MaterialLibrary::default();
        let id = m.add_material(MaterialInfo::new("Felt", Some(2.0))).unwrap();
        m.add_preset(id, Preset::new("Cut", vec![ProcessSettings::with_mode(ProcessMode::Line)])).unwrap();
        let mut a = ArtLibrary::new("Logos");
        let mut p = Project::new(9., 9.);
        p.shapes.push(Shape::new(ShapeKind::Ellipse { rx: 1., ry: 1. }, None).into());
        a.add("dot", p, None, []).unwrap();
        let mut prefs = Preferences::default();
        prefs.appearance.ui_scale = 1.5;
        prefs.general.automatic_updates = false;
        prefs.general.integration_bridge = true;
        prefs.general.update_url = Some("https://example.org".into());
        prefs.recent.add(Path::new("/private"), now());
        Bundle {
            devices: vec![DeviceProfile { name: "Big".into(), ..Default::default() }],
            materials: Some(m),
            art: [("Logos".into(), a.to_bytes().unwrap())].into(),
            preferences: Some(prefs),
            hotkeys: Some(Overrides([("save".to_owned(), vec!["F2".parse().unwrap()])].into())),
            image_presets: [("Photo".into(), ImageSettings::default())].into(),
            gcode_profiles: [("Mine".into(), serde_json::json!({"start": "M4"}))].into(),
        }
    }
    struct Home(Preferences, MaterialLibrary, Overrides, tempfile::TempDir);
    impl Home {
        fn new() -> Self {
            Self(Default::default(), Default::default(), Default::default(), tempfile::tempdir().unwrap())
        }
        fn target(&mut self) -> Target<'_> {
            Target { preferences: &mut self.0, materials: &mut self.1, hotkeys: &mut self.2, art_dir: self.3.path() }
        }
    }
    fn all(r: Resolution) -> BTreeMap<BundleSection, Resolution> {
        full().sections().into_iter().map(|s| (s, r)).collect()
    }
    #[test]
    fn round_trip_without_private_parts() {
        let b = full();
        let r = Bundle::from_bytes(&b.to_bytes("0.1.0", "Workshop", now()).unwrap(), "t").unwrap();
        assert!(r.warnings.is_empty());
        let (m, got) = r.value;
        assert_eq!((m.description.as_str(), m.sections.len()), ("Workshop", 7));
        let p = got.preferences.as_ref().unwrap();
        assert_eq!((p.appearance.ui_scale, p.recent.files().len(), p.general.automatic_updates), (1.5, 0, true));
        assert_eq!(got, Bundle { preferences: got.preferences.clone(), ..b });
        assert!(Bundle::default().to_bytes("", "", now()).is_err());
        assert!(Bundle::from_bytes(b"PK", "t").is_err());
    }
    #[test]
    fn only_listed_sections_are_used() {
        let part = Bundle { hotkeys: full().hotkeys, ..Default::default() };
        let (m, got) = Bundle::from_bytes(&part.to_bytes("", "", now()).unwrap(), "t").unwrap().value;
        assert_eq!((m.sections.len(), &got), (1, &part));
        let mut h = Home::new();
        assert!(full().apply(&mut h.target(), &[(BundleSection::Devices, Resolution::TakeTheirs)].into()).unwrap().len() == 1);
        assert_eq!((h.0.devices.len(), h.0.appearance.ui_scale, h.1.materials.len(), h.2.0.len()), (1, 1.0, 0, 0));
    }
    #[test]
    fn preview_and_apply() {
        let mut h = Home::new();
        let b = full();
        let p = b.preview(&h.target());
        assert_eq!(p.len(), 8);
        assert!(p.iter().all(|e| e.state == EntryState::New || e.section == BundleSection::Preferences));
        assert!(b.apply(&mut h.target(), &all(Resolution::KeepBoth)).is_err());
        assert!(h.0 == Preferences::default() && h.1.materials.is_empty(), "nothing changes on error");
        b.apply(&mut h.target(), &all(Resolution::TakeTheirs)).unwrap();
        assert!(h.0.general.automatic_updates && !h.0.general.integration_bridge && h.0.appearance.ui_scale == 1.5);
        assert!(h.3.path().join("Logos.taglio-art").exists());
        // The test bundle still carries the update settings that a file never contains.
        let clean = Bundle { preferences: b.preferences.as_ref().map(scrub), ..b.clone() };
        assert!(clean.preview(&h.target()).iter().all(|e| e.state == EntryState::Same));
        assert!(clean.apply(&mut h.target(), &all(Resolution::TakeTheirs)).unwrap().is_empty());
    }
    #[test]
    fn conflicts() {
        let b = Bundle { preferences: None, ..full() };
        let conflicted = || {
            let mut h = Home::new();
            b.apply(&mut h.target(), &all(Resolution::TakeTheirs)).unwrap();
            h.0.devices[0].width = 999.0;
            h.0.image_presets.get_mut("Photo").unwrap().gamma = 2.0;
            h.0.gcode_profiles.insert("Mine".into(), Value::Null);
            h.1.materials[0].presets[0].layers[0].passes = 9;
            h.2.0.insert("save".into(), vec![]);
            std::fs::write(h.3.path().join("Logos.taglio-art"), "mine").unwrap();
            h
        };
        let mut h = conflicted();
        let n = b.preview(&h.target()).iter().filter(|e| e.state == EntryState::Conflict).count();
        assert_eq!(n, 6);
        assert!(b.apply(&mut h.target(), &all(Resolution::KeepMine)).unwrap().is_empty());
        assert_eq!((h.0.devices[0].width, h.0.devices.len()), (999.0, 1));
        let id = h.0.devices[0].id;
        assert_eq!(b.apply(&mut h.target(), &all(Resolution::TakeTheirs)).unwrap().len(), 6);
        assert_eq!((h.0.devices[0].width, h.0.devices[0].id, h.0.devices.len()), (400.0, id, 1));
        assert_eq!(h.1, b.materials.clone().unwrap());
        let mut h = conflicted();
        b.apply(&mut h.target(), &all(Resolution::KeepBoth)).unwrap();
        assert_eq!(h.0.devices.iter().map(|d| d.name.as_str()).collect::<Vec<_>>(), ["Big", "Big (2)"]);
        assert_eq!((h.0.image_presets.len(), h.0.gcode_profiles.len(), h.1.presets().count(), h.2.0["save"].len()), (2, 2, 2, 0));
        assert!(h.3.path().join("Logos (2).taglio-art").exists());
    }
    #[test]
    fn hostile_names_and_passwords() {
        for (n, want) in [("../../x", "_.._x"), ("CON", "art_CON"), ("com1.x", "art_com1.x"), ("...", "art_"), ("Loghi è", "Loghi è")] {
            assert_eq!(file_name(n), want);
        }
        let connection = taglio_document::device::Connection::Http { url: "http://me:pw@host/".into() };
        let b = Bundle { devices: vec![DeviceProfile { connection, ..Default::default() }], ..Default::default() };
        assert_eq!(b.warnings().len(), 1);
    }
}
