//! Safe files: atomic writes with one previous version, versioned JSON envelopes, folders per
//! operating system.
use crate::{LibraryError, Result, Time};
use serde::{Serialize, de::DeserializeOwned};
use serde_json::Value;
use std::ffi::OsString;
use std::io::Write;
use std::path::{Path, PathBuf};

/// Largest JSON file that is read into memory.
const MAX_JSON: u64 = 256 << 20;

// ---------------------------------------------------------------- folders

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Os {
    Windows,
    MacOs,
    /// Linux and other systems following the XDG base directory specification.
    Xdg,
}
impl Os {
    pub const fn current() -> Self {
        if cfg!(windows) {
            Self::Windows
        } else if cfg!(target_os = "macos") {
            Self::MacOs
        } else {
            Self::Xdg
        }
    }
}
/// Where Taglio keeps its files. Folders are created on the first write.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Dirs {
    /// Preferences and hotkeys.
    pub config: PathBuf,
    /// Libraries, backups and autosaves.
    pub data: PathBuf,
    /// Can be deleted at any time.
    pub cache: PathBuf,
}
impl Dirs {
    /// `TAGLIO_HOME` wins, then portable mode, then the folders of the operating system.
    pub fn resolve() -> Result<Self> {
        if let Some(p) = std::env::var_os("TAGLIO_HOME").filter(|v| !v.is_empty()) {
            return Ok(Self::rooted(p));
        }
        let exe = std::env::current_exe().ok();
        if let Some(d) = exe.as_deref().and_then(Path::parent).and_then(Self::portable) {
            return Ok(d);
        }
        Self::from_env(Os::current(), &|k| std::env::var_os(k))
    }
    /// Everything below one folder.
    pub fn rooted(root: impl Into<PathBuf>) -> Self {
        let r = root.into();
        Self { config: r.join("config"), data: r.join("data"), cache: r.join("cache") }
    }
    /// Portable mode: active when a file called `portable.txt` lies next to the program.
    pub fn portable(program_dir: &Path) -> Option<Self> {
        program_dir.join("portable.txt").is_file().then(|| Self::rooted(program_dir.join("taglio-data")))
    }
    pub fn from_env(os: Os, var: &dyn Fn(&str) -> Option<OsString>) -> Result<Self> {
        // Relative values are invalid according to the XDG specification and useless elsewhere.
        // `has_root` instead of `is_absolute`: the rules are testable for every system on any host.
        let get = |k: &str| var(k).map(PathBuf::from).filter(|p| p.has_root());
        let need = |k: &str| {
            get(k).ok_or_else(|| {
                LibraryError::Invalid(format!(
                    "the environment variable {k} is not set; set TAGLIO_HOME to choose a folder for Taglio's files"
                ))
            })
        };
        Ok(match os {
            Os::Windows => {
                let local = need("LOCALAPPDATA")?.join("Taglio");
                Self { config: need("APPDATA")?.join("Taglio"), data: local.join("data"), cache: local.join("cache") }
            }
            Os::MacOs => {
                let lib = need("HOME")?.join("Library");
                let app = lib.join("Application Support").join("Taglio");
                Self { config: app.join("config"), data: app.join("data"), cache: lib.join("Caches").join("Taglio") }
            }
            Os::Xdg => {
                let dir = |k: &str, fallback: &str| match get(k) {
                    Some(p) => Ok(p.join("taglio")),
                    None => need("HOME").map(|h| h.join(fallback).join("taglio")),
                };
                Self {
                    config: dir("XDG_CONFIG_HOME", ".config")?,
                    data: dir("XDG_DATA_HOME", ".local/share")?,
                    cache: dir("XDG_CACHE_HOME", ".cache")?,
                }
            }
        })
    }
    pub fn preferences_file(&self) -> PathBuf {
        self.config.join("preferences.json")
    }
    pub fn hotkeys_file(&self) -> PathBuf {
        self.config.join("hotkeys.json")
    }
    /// User-supplied translations, `<locale>.ftl`.
    pub fn translations(&self) -> PathBuf {
        self.config.join("translations")
    }
    pub fn materials_file(&self) -> PathBuf {
        self.data.join("library.taglio-materials")
    }
    pub fn art(&self) -> PathBuf {
        self.data.join("art")
    }
    pub fn preference_backups(&self) -> PathBuf {
        self.data.join("preference-backups")
    }
    pub fn machine_backups(&self) -> PathBuf {
        self.data.join("machine-backups")
    }
    pub fn bridge_file(&self) -> PathBuf {
        self.data.join("bridge.json")
    }
}

// ---------------------------------------------------------------- atomic files

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Previous {
    /// Copy the old content to `<name>.bak` first.
    Keep,
    Discard,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Access {
    Normal,
    /// Readable by the current user only. On Windows this relies on the folder's inherited rights.
    Private,
}
/// `name.ext` -> `name.ext.<suffix>`
pub fn sibling(path: &Path, suffix: &str) -> PathBuf {
    let mut s = path.as_os_str().to_owned();
    s.push(".");
    s.push(suffix);
    s.into()
}
/// The file is either completely old or completely new, also after a crash or power loss.
pub fn write_atomic(path: &Path, bytes: &[u8], previous: Previous) -> Result<()> {
    write_atomic_with(path, bytes, previous, Access::Normal)
}
pub(crate) fn write_atomic_with(path: &Path, bytes: &[u8], previous: Previous, access: Access) -> Result<()> {
    // Write through a symbolic link instead of replacing it: people link their settings.
    let linked = std::fs::symlink_metadata(path).is_ok_and(|m| m.is_symlink());
    let path = &if linked { std::fs::canonicalize(path).map_err(LibraryError::io("follow", path))? } else { path.to_owned() };
    if previous == Previous::Keep && path.exists() {
        let old = std::fs::read(path).map_err(LibraryError::io("read", path))?;
        replace(&sibling(path, "bak"), &old, access)?;
    }
    replace(path, bytes, access)
}
fn replace(path: &Path, bytes: &[u8], access: Access) -> Result<()> {
    let dir = path.parent().filter(|p| !p.as_os_str().is_empty()).unwrap_or(Path::new("."));
    std::fs::create_dir_all(dir).map_err(LibraryError::io("create the folder", dir))?;
    let mut b = tempfile::Builder::new();
    b.prefix(".taglio-").suffix(".tmp");
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let mode = if access == Access::Private { 0o600 } else { 0o666 };
        b.permissions(std::fs::Permissions::from_mode(mode));
    }
    #[cfg(not(unix))]
    let _ = access;
    let mut t = b.tempfile_in(dir).map_err(LibraryError::io("create a file in", dir))?;
    t.write_all(bytes).and_then(|()| t.flush()).and_then(|()| t.as_file().sync_all()).map_err(LibraryError::io("write", path))?;
    t.persist(path).map_err(|e| LibraryError::io("replace", path)(e.error))?;
    // The rename itself must reach the disk too. Not every file system supports this.
    #[cfg(unix)]
    if let Ok(d) = std::fs::File::open(dir) {
        let _ = d.sync_all();
    }
    Ok(())
}
pub(crate) fn read_limited(path: &Path, limit: u64) -> Result<Vec<u8>> {
    use std::io::Read;
    let f = std::fs::File::open(path).map_err(LibraryError::io("open", path))?;
    let mut v = vec![];
    f.take(limit + 1).read_to_end(&mut v).map_err(LibraryError::io("read", path))?;
    if v.len() as u64 > limit {
        return Err(LibraryError::Invalid(format!("'{}' is larger than {} MB", path.display(), limit >> 20)));
    }
    Ok(v)
}

// ---------------------------------------------------------------- envelopes

/// A value stored as `{ "format": …, "version": …, "data": … }`.
pub trait Stored: Serialize + DeserializeOwned {
    const FORMAT: &'static str;
    const VERSION: u32;
    /// Convert `data` from version `from` to `from + 1`. Called repeatedly until `VERSION`.
    fn migrate(from: u32, data: Value) -> std::result::Result<Value, String> {
        let _ = data;
        Err(format!("version {from} is not supported"))
    }
    /// Repair a freshly read value; every change must be reported.
    fn check(&mut self) -> Vec<String> {
        vec![]
    }
}
/// A value with everything the user should know about how it was read.
#[derive(Debug, Clone, PartialEq)]
pub struct Loaded<T> {
    pub value: T,
    pub warnings: Vec<String>,
}
pub fn encode<T: Stored>(v: &T) -> Result<Vec<u8>> {
    #[derive(Serialize)]
    struct Out<'a, T> {
        format: &'a str,
        version: u32,
        data: &'a T,
    }
    let bytes = serde_json::to_vec_pretty(&Out { format: T::FORMAT, version: T::VERSION, data: v })
        .map_err(|e| LibraryError::Invalid(format!("cannot store the {}: {e}", T::FORMAT)))?;
    // JSON turns NaN and infinity into null, which could not be read again.
    decode::<T>(&bytes, T::FORMAT)
        .map_err(|e| LibraryError::Invalid(format!("the {} contains a value that cannot be stored: {e}", T::FORMAT)))?;
    Ok(bytes)
}
/// `what` names the source in error messages.
pub fn decode<T: Stored>(bytes: &[u8], what: &str) -> Result<Loaded<T>> {
    let bad = |d: &dyn std::fmt::Display| LibraryError::corrupt(what, d);
    let v: Value = serde_json::from_slice(bytes.strip_prefix(b"\xef\xbb\xbf").unwrap_or(bytes)).map_err(|e| bad(&e))?;
    let Value::Object(mut o) = v else { return Err(bad(&"it does not start with an object")) };
    let format = o.get("format").and_then(Value::as_str).ok_or_else(|| bad(&"the format name is missing"))?;
    if format != T::FORMAT {
        return Err(LibraryError::WrongFormat { expected: T::FORMAT.into(), found: format.into() });
    }
    let version = o.get("version").and_then(Value::as_u64).ok_or_else(|| bad(&"the version is missing"))?;
    let version = u32::try_from(version).unwrap_or(u32::MAX);
    if version > T::VERSION {
        return Err(LibraryError::TooNew { format: T::FORMAT.into(), found: version, supported: T::VERSION });
    }
    let mut data = o.remove("data").ok_or_else(|| bad(&"the data is missing"))?;
    let mut warnings = vec![];
    for from in version..T::VERSION {
        data = T::migrate(from, data).map_err(|e| bad(&e))?;
    }
    if version < T::VERSION {
        warnings.push(format!("'{what}' was converted from version {version} to {}", T::VERSION));
    }
    let mut value: T = serde_json::from_value(data).map_err(|e| bad(&e))?;
    warnings.extend(value.check());
    Ok(Loaded { value, warnings })
}
/// Atomic write that keeps the last good version as `.bak`. A damaged file is kept as `.damaged`,
/// a file from a newer Taglio is never overwritten.
pub fn save<T: Stored>(path: &Path, v: &T) -> Result<()> {
    let bytes = encode(v)?;
    let mut previous = Previous::Discard;
    if path.exists() {
        let old = std::fs::read(path).map_err(LibraryError::io("read", path))?;
        match decode::<T>(&old, &path.display().to_string()) {
            Ok(_) => previous = Previous::Keep,
            Err(e @ (LibraryError::TooNew { .. } | LibraryError::WrongFormat { .. })) => return Err(e),
            Err(_) => write_atomic(&sibling(path, "damaged"), &old, Previous::Discard)?,
        }
    }
    write_atomic(path, &bytes, previous)
}
fn load_one<T: Stored>(path: &Path) -> Result<Loaded<T>> {
    decode(&read_limited(path, MAX_JSON)?, &path.display().to_string())
}
/// `None` when neither the file nor its `.bak` exists. A damaged or missing file falls back to
/// `.bak` with a warning.
pub fn load<T: Stored>(path: &Path) -> Result<Option<Loaded<T>>> {
    let bak = sibling(path, "bak");
    let first = if path.exists() { load_one::<T>(path) } else { Err(LibraryError::NotFound(format!("'{}'", path.display()))) };
    match first {
        Ok(v) => Ok(Some(v)),
        Err(e @ (LibraryError::TooNew { .. } | LibraryError::WrongFormat { .. })) => Err(e),
        Err(LibraryError::NotFound(_)) if !bak.exists() => Ok(None),
        Err(e) if bak.exists() => match load_one::<T>(&bak) {
            Ok(mut v) => {
                v.warnings.insert(0, format!("{e}. The previous version was loaded instead; the latest changes may be missing."));
                Ok(Some(v))
            }
            Err(_) => Err(e),
        },
        Err(e) => Err(e),
    }
}
/// Like [`load`], but starts with defaults (and a warning) when nothing readable is left.
/// A file from a newer Taglio is still an error, so that it is not replaced.
pub fn load_or_default<T: Stored + Default>(path: &Path) -> Result<Loaded<T>> {
    match load(path) {
        Ok(v) => Ok(v.unwrap_or_else(|| Loaded { value: T::default(), warnings: vec![] })),
        Err(e @ LibraryError::Corrupt { .. }) => {
            Ok(Loaded { value: T::default(), warnings: vec![format!("{e}. Default values are used; the damaged file will be kept.")] })
        }
        Err(e) => Err(e),
    }
}

// ---------------------------------------------------------------- time-stamped files

const STAMP: &str = "%Y%m%dT%H%M%S%3fZ";
/// A free path `<dir>/<stamp>-<n>.json`. Names sort by time, then by order of creation.
pub(crate) fn stamped_path(dir: &Path, now: Time) -> PathBuf {
    let stamp = now.format(STAMP).to_string();
    let number = |p: &Path| p.file_stem()?.to_str()?.strip_prefix(&*stamp)?.strip_prefix('-')?.parse::<u32>().ok();
    let used = std::fs::read_dir(dir).into_iter().flatten().flatten().filter_map(|f| number(&f.path())).max();
    dir.join(format!("{stamp}-{:04}.json", used.map_or(0, |n| n + 1)))
}
/// Time-stamped files of a folder, newest first. Other files are ignored.
pub(crate) fn stamped_files(dir: &Path) -> Result<Vec<(PathBuf, Time)>> {
    let mut v = vec![];
    let rd = match std::fs::read_dir(dir) {
        Ok(rd) => rd,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(v),
        Err(e) => return Err(LibraryError::io("list", dir)(e)),
    };
    for f in rd.flatten() {
        let p = f.path();
        let Some(name) = p.file_name().and_then(|n| n.to_str()).and_then(|n| n.strip_suffix(".json")) else { continue };
        let stamp = name.split('-').next().unwrap_or(name);
        if let Ok(t) = chrono::NaiveDateTime::parse_from_str(stamp, STAMP) {
            v.push((p, t.and_utc()));
        }
    }
    v.sort_by(|a, b| b.0.file_name().cmp(&a.0.file_name()));
    Ok(v)
}
pub(crate) fn remove_file(path: &Path) -> Result<()> {
    std::fs::remove_file(path).map_err(LibraryError::io("delete", path))
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde::Deserialize;
    #[derive(Debug, Default, PartialEq, Serialize, Deserialize)]
    struct Doc {
        n: f64,
    }
    impl Stored for Doc {
        const FORMAT: &'static str = "test-doc";
        const VERSION: u32 = 2;
        fn migrate(from: u32, mut d: Value) -> std::result::Result<Value, String> {
            match from {
                0 => d["m"] = d["old"].take(),
                1 => d["n"] = d["m"].take(),
                _ => return Err("unknown".into()),
            }
            Ok(d)
        }
    }
    #[test]
    fn save_load_and_bak() {
        let d = tempfile::tempdir().unwrap();
        let p = d.path().join("deep/er/x.json");
        assert!(load::<Doc>(&p).unwrap().is_none());
        save(&p, &Doc { n: 1.0 }).unwrap();
        assert!(!sibling(&p, "bak").exists());
        save(&p, &Doc { n: 2.0 }).unwrap();
        assert_eq!(load::<Doc>(&p).unwrap().unwrap(), Loaded { value: Doc { n: 2.0 }, warnings: vec![] });
        assert_eq!(load::<Doc>(&sibling(&p, "bak")).unwrap().unwrap().value.n, 1.0);
        assert_eq!(std::fs::read_dir(p.parent().unwrap()).unwrap().count(), 2, "no temporary files stay behind");
    }
    #[test]
    fn corrupt_falls_back_and_good_bak_survives() {
        let d = tempfile::tempdir().unwrap();
        let p = d.path().join("x.json");
        save(&p, &Doc { n: 1.0 }).unwrap();
        save(&p, &Doc { n: 2.0 }).unwrap();
        for junk in [&b"{\"format\":\"test-doc\",\"ver"[..], b"", b"\0\0\0", b"[]", b"{\"format\":\"test-doc\",\"version\":2}"] {
            std::fs::write(&p, junk).unwrap();
            let l = load::<Doc>(&p).unwrap().unwrap();
            assert_eq!((l.value.n, l.warnings.len()), (1.0, 1), "{junk:?}");
        }
        std::fs::write(&p, b"junk").unwrap();
        save(&p, &Doc { n: 3.0 }).unwrap();
        assert_eq!(std::fs::read(sibling(&p, "damaged")).unwrap(), b"junk");
        assert_eq!(load::<Doc>(&sibling(&p, "bak")).unwrap().unwrap().value.n, 1.0, "junk must not replace the good copy");
        std::fs::remove_file(&p).unwrap();
        assert_eq!(load::<Doc>(&p).unwrap().unwrap().value.n, 1.0);
        std::fs::write(&p, b"x").unwrap();
        std::fs::write(sibling(&p, "bak"), b"y").unwrap();
        assert!(matches!(load::<Doc>(&p), Err(LibraryError::Corrupt { .. })));
        assert_eq!(load_or_default::<Doc>(&p).unwrap().warnings.len(), 1);
    }
    #[test]
    fn versions() {
        let l = decode::<Doc>(br#"{"format":"test-doc","version":0,"data":{"old":7}}"#, "t").unwrap();
        assert_eq!((l.value.n, l.warnings.len()), (7.0, 1));
        assert!(matches!(decode::<Doc>(br#"{"format":"other","version":0,"data":{}}"#, "t"), Err(LibraryError::WrongFormat { .. })));
        let d = tempfile::tempdir().unwrap();
        let p = d.path().join("x.json");
        let newer = br#"{"format":"test-doc","version":99,"data":{}}"#;
        std::fs::write(&p, newer).unwrap();
        assert!(matches!(load_or_default::<Doc>(&p), Err(LibraryError::TooNew { found: 99, .. })));
        assert!(save(&p, &Doc { n: 1.0 }).is_err());
        assert_eq!(std::fs::read(&p).unwrap(), newer);
    }
    #[test]
    fn unstorable_numbers_are_refused() {
        assert!(encode(&Doc { n: f64::NAN }).is_err());
    }
    #[test]
    fn folders() {
        let env = |pairs: &'static [(&str, &str)]| move |k: &str| pairs.iter().find(|p| p.0 == k).map(|p| OsString::from(p.1));
        let w = Dirs::from_env(Os::Windows, &env(&[("APPDATA", "/r"), ("LOCALAPPDATA", "/l")])).unwrap();
        assert_eq!((w.config, w.cache), (PathBuf::from("/r/Taglio"), PathBuf::from("/l/Taglio/cache")));
        let m = Dirs::from_env(Os::MacOs, &env(&[("HOME", "/Users/x")])).unwrap();
        assert_eq!(m.data, PathBuf::from("/Users/x/Library/Application Support/Taglio/data"));
        let x = Dirs::from_env(Os::Xdg, &env(&[("HOME", "/home/x"), ("XDG_DATA_HOME", "/d"), ("XDG_CACHE_HOME", "relative")])).unwrap();
        assert_eq!((x.config, x.data, x.cache), ("/home/x/.config/taglio".into(), "/d/taglio".into(), "/home/x/.cache/taglio".into()));
        assert!(Dirs::from_env(Os::Xdg, &env(&[])).is_err());
        let d = tempfile::tempdir().unwrap();
        assert!(Dirs::portable(d.path()).is_none());
        std::fs::write(d.path().join("portable.txt"), "").unwrap();
        assert!(Dirs::portable(d.path()).unwrap().config.starts_with(d.path()));
    }
}
