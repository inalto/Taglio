//! Dated backups of the settings stored in a machine controller.
use crate::store::{self, Loaded, Previous, Stored};
use crate::{LibraryError, Result, Time};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};
use taglio_document::DeviceId;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum BackupOrigin {
    /// Made by the user; never deleted automatically.
    Manual,
    /// Taken right before Taglio changed settings.
    BeforeWrite,
    OnConnect,
    /// Read from a file; never deleted automatically.
    Imported,
}
impl BackupOrigin {
    fn is_automatic(self) -> bool {
        matches!(self, Self::BeforeWrite | Self::OnConnect)
    }
}
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct MachineBackup {
    pub device: DeviceId,
    pub device_name: String,
    /// Adapter key and firmware text, to warn before restoring to something else.
    pub controller: String,
    pub taken: Time,
    pub origin: BackupOrigin,
    #[serde(default)]
    pub note: String,
    /// Setting name, for example `$110`, to its value exactly as the controller reports it.
    pub settings: BTreeMap<String, String>,
}
impl Stored for MachineBackup {
    const FORMAT: &'static str = "taglio-machine-settings";
    const VERSION: u32 = 1;
}
#[derive(Debug, Clone, PartialEq)]
pub struct BackupEntry {
    pub path: PathBuf,
    pub backup: MachineBackup,
}
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SettingChange {
    pub name: String,
    pub before: Option<String>,
    pub after: Option<String>,
}
#[derive(Debug, Clone)]
pub struct MachineBackups {
    pub dir: PathBuf,
    /// Automatic backups kept per device.
    pub keep: usize,
}
impl MachineBackups {
    pub fn new(dir: impl Into<PathBuf>, keep: usize) -> Self {
        Self { dir: dir.into(), keep }
    }
    fn folder(&self, d: DeviceId) -> PathBuf {
        self.dir.join(d.to_string())
    }
    /// An automatic backup equal to the latest one is not written again: `None`.
    pub fn create(&self, b: &MachineBackup) -> Result<Option<PathBuf>> {
        if b.settings.is_empty() {
            return Err(LibraryError::Invalid("the machine reported no settings, so there is nothing to back up".into()));
        }
        let dir = self.folder(b.device);
        let before = self.list(b.device)?.value;
        if b.origin.is_automatic() && before.first().is_some_and(|l| l.backup.settings == b.settings && l.backup.controller == b.controller)
        {
            return Ok(None);
        }
        let path = store::stamped_path(&dir, b.taken);
        store::write_atomic(&path, &store::encode(b)?, Previous::Discard)?;
        let after = self.list(b.device)?.value;
        for old in after.iter().filter(|e| e.backup.origin.is_automatic()).skip(self.keep.max(1)).filter(|e| e.path != path) {
            store::remove_file(&old.path)?;
        }
        Ok(Some(path))
    }
    /// Newest first. Unreadable backups become warnings.
    pub fn list(&self, d: DeviceId) -> Result<Loaded<Vec<BackupEntry>>> {
        let mut out = Loaded { value: vec![], warnings: vec![] };
        for (path, _) in store::stamped_files(&self.folder(d))? {
            match store::load::<MachineBackup>(&path) {
                Ok(Some(b)) => out.value.push(BackupEntry { path, backup: b.value }),
                Ok(None) => {}
                Err(e) => out.warnings.push(e.to_string()),
            }
        }
        Ok(out)
    }
    pub fn delete(&self, e: &BackupEntry) -> Result<()> {
        store::remove_file(&e.path)
    }
    pub fn export(b: &MachineBackup, path: &Path) -> Result<()> {
        store::write_atomic(path, &store::encode(b)?, Previous::Discard)
    }
    /// Reads an exported file and stores it for `device`.
    pub fn import(&self, path: &Path, device: DeviceId, now: Time) -> Result<MachineBackup> {
        let b = store::load::<MachineBackup>(path)?.ok_or_else(|| LibraryError::NotFound(format!("'{}'", path.display())))?.value;
        let b = MachineBackup {
            device,
            taken: now,
            origin: BackupOrigin::Imported,
            note: format!("Taken {} from {}", b.taken.format("%Y-%m-%d %H:%M UTC"), b.device_name),
            ..b
        };
        self.create(&b)?;
        Ok(b)
    }
}
/// What writing `after` over `before` would change, for the confirmation dialog.
pub fn diff(before: &BTreeMap<String, String>, after: &BTreeMap<String, String>) -> Vec<SettingChange> {
    let names: BTreeSet<_> = before.keys().chain(after.keys()).collect();
    let change = |n: &&String| SettingChange { name: (*n).clone(), before: before.get(*n).cloned(), after: after.get(*n).cloned() };
    names.iter().map(change).filter(|c| c.before != c.after).collect()
}
#[cfg(test)]
mod tests {
    use super::*;
    fn backup(d: DeviceId, s: i64, origin: BackupOrigin, v: i64) -> MachineBackup {
        let taken = chrono::DateTime::from_timestamp(1_790_000_000 + s, 0).unwrap();
        let settings = [("$110".to_owned(), v.to_string()), ("$32".to_owned(), "1".to_owned())].into();
        MachineBackup { device: d, device_name: "K40".into(), controller: "grbl 1.1h".into(), taken, origin, note: String::new(), settings }
    }
    #[test]
    fn retention_origin_and_import() {
        let t = tempfile::tempdir().unwrap();
        let m = MachineBackups::new(t.path().join("m"), 2);
        let (d, e) = (DeviceId::new(), DeviceId::new());
        m.create(&backup(d, 0, BackupOrigin::Manual, 0)).unwrap().unwrap();
        for i in 1..6 {
            m.create(&backup(d, i, BackupOrigin::BeforeWrite, i)).unwrap().unwrap();
        }
        assert!(m.create(&backup(d, 9, BackupOrigin::OnConnect, 5)).unwrap().is_none());
        let l = m.list(d).unwrap().value;
        assert_eq!(l.iter().map(|b| b.backup.settings["$110"].as_str()).collect::<Vec<_>>(), ["5", "4", "0"]);
        assert!(m.list(e).unwrap().value.is_empty());
        let f = t.path().join("x.json");
        MachineBackups::export(&l[0].backup, &f).unwrap();
        let i = m.import(&f, e, l[0].backup.taken).unwrap();
        assert_eq!((i.device, i.origin, m.list(e).unwrap().value.len()), (e, BackupOrigin::Imported, 1));
        std::fs::write(&l[0].path, "junk").unwrap();
        assert_eq!((m.list(d).unwrap().value.len(), m.list(d).unwrap().warnings.len()), (2, 1));
        m.delete(&l[1]).unwrap();
        assert_eq!(m.list(d).unwrap().value.len(), 1);
        assert!(m.create(&MachineBackup { settings: BTreeMap::new(), ..l[0].backup.clone() }).is_err());
    }
    #[test]
    fn differences() {
        let a = [("a", "1"), ("b", "2"), ("c", "3")].map(|(k, v)| (k.to_owned(), v.to_owned())).into();
        let b = [("a", "1"), ("b", "9"), ("d", "4")].map(|(k, v)| (k.to_owned(), v.to_owned())).into();
        let d = diff(&a, &b);
        assert_eq!(
            d.iter().map(|c| (c.name.as_str(), c.before.as_deref(), c.after.as_deref())).collect::<Vec<_>>(),
            [("b", Some("2"), Some("9")), ("c", Some("3"), None), ("d", None, Some("4"))]
        );
    }
}
