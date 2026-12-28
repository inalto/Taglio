//! The `.taglio` container: a ZIP file with `manifest.json`, `project.json` and one entry per
//! binary resource. See `save` for the write protocol and `MIGRATIONS` for older layouts.
use crate::*;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::io::{Cursor, Read, Write};
use taglio_document::{ProjectId, Resource, ResourceId, SCHEMA_VERSION};

const FORMAT: &str = "taglio-project";
const MAX_JSON: u64 = 1 << 30;
const MAX_RESOURCE: u64 = 1 << 30;
const MAX_TOTAL: u64 = 4 << 30;
const MAX_ENTRIES: usize = 100_000;
/// Nesting of the JSON text; one group level uses three. Enforced on save too, so that every saved
/// file can be opened again.
const MAX_DEPTH: usize = 600;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Manifest {
    pub format: String,
    pub schema: u32,
    #[serde(default)]
    pub app_version: String,
    /// Present in recovery snapshots only.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub autosave: Option<AutosaveInfo>,
}
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AutosaveInfo {
    /// File the snapshot belongs to; `None` for projects that were never saved.
    pub original: Option<PathBuf>,
    /// Milliseconds since the Unix epoch, as passed in by the caller.
    pub saved_at_ms: u64,
}
#[derive(Debug, Clone, PartialEq)]
pub struct Loaded {
    pub project: Project,
    pub warnings: Vec<String>,
}

type Migration = fn(&mut Value) -> std::result::Result<(), String>;
/// Upgrades from schema `n` to `n + 1`, indexed by `n`.
const MIGRATIONS: [Migration; SCHEMA_VERSION as usize] = [v0_to_v1];

/// Schema 0 was the pre-release layout: `workspace` was an object and every operation had one
/// `settings` object where `layers` are now.
fn v0_to_v1(v: &mut Value) -> std::result::Result<(), String> {
    let root = v.as_object_mut().ok_or("the project is not an object")?;
    if let Some(w) = root.get_mut("workspace").filter(|w| w.is_object()) {
        let side = |k: &str| w.get(k).and_then(Value::as_f64).ok_or(format!("workspace.{k} is missing"));
        *w = json!([side("width")?, side("height")?]);
    }
    if let Some(ops) = root.get_mut("operations") {
        for o in ops.as_array_mut().ok_or("operations is not a list")? {
            let o = o.as_object_mut().ok_or("an operation is not an object")?;
            if let Some(s) = o.remove("settings") {
                o.insert("layers".into(), json!([s]));
            }
        }
    }
    Ok(())
}
/// Bring a project value of schema `from` up to the current schema.
pub fn migrate(v: &mut Value, from: u32) -> Result<()> {
    for (n, step) in MIGRATIONS.iter().enumerate().skip(from as usize) {
        step(v).map_err(|e| malformed("Taglio", format!("upgrading from schema {n} failed: {e}")))?;
        if let Some(o) = v.as_object_mut() {
            o.insert("schema".into(), json!(n + 1));
        }
    }
    Ok(())
}

/// Deepest nesting of a JSON text, ignoring brackets in strings.
fn json_depth(b: &[u8]) -> usize {
    let (mut depth, mut max, mut in_str, mut esc) = (0usize, 0, false, false);
    for &c in b {
        match (in_str, c) {
            (true, _) if esc => esc = false,
            (true, b'\\') => esc = true,
            (_, b'"') => in_str = !in_str,
            (false, b'{' | b'[') => {
                depth += 1;
                max = max.max(depth);
            }
            (false, b'}' | b']') => depth = depth.saturating_sub(1),
            _ => {}
        }
    }
    max
}
/// Parse on a thread with a large stack: deeply nested groups recurse once per level.
fn parse_project(json: &[u8], from: u32) -> Result<Project> {
    let depth = json_depth(json);
    if depth > MAX_DEPTH {
        return Err(IoError::TooLarge(format!("groups are nested too deeply ({depth} levels of data, the limit is {MAX_DEPTH})")));
    }
    let work = || -> Result<Project> {
        let bad = |e: serde_json::Error| malformed("Taglio", format!("project.json: {e}"));
        let mut d = serde_json::Deserializer::from_slice(json);
        d.disable_recursion_limit();
        if from == SCHEMA_VERSION {
            let p = Project::deserialize(&mut d).map_err(bad)?;
            d.end().map_err(bad)?;
            return Ok(p);
        }
        let mut v = Value::deserialize(&mut d).map_err(bad)?;
        d.end().map_err(bad)?;
        migrate(&mut v, from)?;
        Project::deserialize(v).map_err(bad)
    };
    std::thread::scope(|s| {
        let t = std::thread::Builder::new().stack_size(128 << 20).spawn_scoped(s, work);
        t.map_err(|e| IoError::Invalid(format!("cannot start a reader thread: {e}")))?
            .join()
            .map_err(|_| malformed("Taglio", "project.json could not be interpreted"))?
    })
}

fn pack(p: &Project, autosave: Option<AutosaveInfo>, progress: &mut Progress<'_>) -> Result<Vec<u8>> {
    tick(progress, 0.0)?;
    let mut project = p.clone();
    project.schema = SCHEMA_VERSION;
    let json = serde_json::to_vec(&project).map_err(|e| IoError::Invalid(format!("the project cannot be written: {e}")))?;
    tick(progress, 0.1)?;
    // Read it back before touching the disk: numbers that are not finite become `null` in JSON
    // and would make the file unreadable.
    let again = match parse_project(&json, SCHEMA_VERSION) {
        Ok(p) => serde_json::to_vec(&p).ok(),
        Err(e @ IoError::TooLarge(_)) => return Err(e),
        Err(_) => None,
    };
    if again.as_deref() != Some(&json) {
        return Err(IoError::Invalid(
            "the project was not saved because it contains an invalid number (infinite or undefined). Undo the last change and save again"
                .into(),
        ));
    }
    tick(progress, 0.3)?;
    let manifest = Manifest { format: FORMAT.into(), schema: SCHEMA_VERSION, app_version: env!("CARGO_PKG_VERSION").into(), autosave };
    let manifest = serde_json::to_vec_pretty(&manifest).map_err(|e| IoError::Invalid(e.to_string()))?;
    let fail = |e: &dyn std::fmt::Display| IoError::Invalid(format!("the project container cannot be built: {e}"));
    // No time stamps: equal projects give equal files.
    let deflate = zip::write::SimpleFileOptions::default()
        .compression_method(zip::CompressionMethod::Deflated)
        .last_modified_time(zip::DateTime::default());
    let store = deflate.compression_method(zip::CompressionMethod::Stored);
    let mut z = zip::ZipWriter::new(Cursor::new(vec![]));
    for (name, data) in [("manifest.json", &manifest), ("project.json", &json)] {
        z.start_file(name, deflate).map_err(|e| fail(&e))?;
        z.write_all(data).map_err(|e| fail(&e))?;
    }
    let n = p.resources.len().max(1);
    for (i, (id, r)) in p.resources.iter().filter(|(_, r)| !r.is_missing()).enumerate() {
        if r.bytes.len() as u64 > MAX_RESOURCE {
            return Err(IoError::TooLarge(format!("the resource '{}' is larger than {} MiB", r.name, MAX_RESOURCE >> 20)));
        }
        // PNG, JPEG and WebP are compressed already.
        let packed = r.bytes.starts_with(b"\x89PNG") || r.bytes.starts_with(b"\xFF\xD8") || r.bytes.starts_with(b"RIFF");
        z.start_file(format!("resources/{id}"), if packed { store } else { deflate }).map_err(|e| fail(&e))?;
        z.write_all(&r.bytes).map_err(|e| fail(&e))?;
        tick(progress, 0.3 + 0.7 * (i + 1) as f64 / n as f64)?;
    }
    Ok(z.finish().map_err(|e| fail(&e))?.into_inner())
}

/// The complete file as bytes.
pub fn save_bytes(p: &Project) -> Result<Vec<u8>> {
    pack(p, None, &mut |_| true)
}
/// Save atomically: the new content is written and synced beside the target, the previous version
/// is kept as `<name>.taglio.bak`, then the target is replaced in one step.
pub fn save(path: &Path, p: &Project) -> Result<()> {
    save_with(path, p, &mut |_| true)
}
pub fn save_with(path: &Path, p: &Project, progress: &mut Progress<'_>) -> Result<()> {
    let bytes = pack(p, None, progress)?;
    tick(progress, 1.0)?;
    atomic::write_with_backup(path, &bytes)
}

type Zip<'a> = zip::ZipArchive<Cursor<&'a [u8]>>;
fn open(bytes: &[u8]) -> Result<Zip<'_>> {
    let z = zip::ZipArchive::new(Cursor::new(bytes))
        .map_err(|e| malformed("Taglio", format!("{e}. If a .bak file exists beside it, open that one")))?;
    if z.len() > MAX_ENTRIES {
        return Err(IoError::TooLarge(format!("{} entries in the container", z.len())));
    }
    Ok(z)
}
/// Read an entry without trusting its declared size. `None` when it does not exist.
fn entry(z: &mut Zip<'_>, name: &str, limit: u64) -> Result<Option<Vec<u8>>> {
    let f = match z.by_name(name) {
        Ok(f) => f,
        Err(zip::result::ZipError::FileNotFound) => return Ok(None),
        Err(e) => return Err(malformed("Taglio", format!("{name}: {e}"))),
    };
    let mut v = vec![];
    f.take(limit + 1).read_to_end(&mut v).map_err(|e| malformed("Taglio", format!("{name}: {e}")))?;
    if v.len() as u64 > limit {
        return Err(IoError::TooLarge(format!("'{name}' is larger than {} MiB when unpacked", limit >> 20)));
    }
    Ok(Some(v))
}
fn manifest(z: &mut Zip<'_>) -> Result<Manifest> {
    let m = entry(z, "manifest.json", 1 << 20)?.ok_or_else(|| malformed("Taglio", "manifest.json is missing"))?;
    // Look at the version first: a newer manifest may have another structure.
    let v: Value = serde_json::from_slice(&m).map_err(|e| malformed("Taglio", format!("manifest.json: {e}")))?;
    if v.get("format").and_then(Value::as_str) != Some(FORMAT) {
        return Err(malformed("Taglio", "the manifest names another format"));
    }
    if let Some(found) = v.get("schema").and_then(Value::as_u64).filter(|s| *s > SCHEMA_VERSION as u64) {
        return Err(IoError::NewerVersion { found, supported: SCHEMA_VERSION });
    }
    serde_json::from_value(v).map_err(|e| malformed("Taglio", format!("manifest.json: {e}")))
}
fn unpack(bytes: &[u8], limits: (u64, u64, u64), progress: &mut Progress<'_>) -> Result<Loaded> {
    let (max_json, max_resource, max_total) = limits;
    tick(progress, 0.0)?;
    let mut z = open(bytes)?;
    let m = manifest(&mut z)?;
    let json = entry(&mut z, "project.json", max_json)?.ok_or_else(|| malformed("Taglio", "project.json is missing"))?;
    tick(progress, 0.2)?;
    let mut project = parse_project(&json, m.schema)?;
    if project.schema != SCHEMA_VERSION {
        return Err(malformed(
            "Taglio",
            format!("manifest and project disagree on the schema version ({} and {})", m.schema, project.schema),
        ));
    }
    let mut warnings = vec![];
    if m.schema < SCHEMA_VERSION {
        warnings.push(format!("the project was upgraded from file schema {}; saving it writes the current format", m.schema));
    }
    let (mut total, n) = (json.len() as u64, project.resources.len().max(1));
    for (i, (id, r)) in project.resources.iter_mut().enumerate() {
        let data = match entry(&mut z, &format!("resources/{id}"), max_resource) {
            Ok(d) => d,
            Err(e @ IoError::TooLarge(_)) => return Err(e),
            Err(e) => {
                warnings.push(format!("the resource '{}' is damaged and must be relinked: {e}", r.name));
                continue;
            }
        };
        match data {
            None => warnings.push(format!("the resource '{}' is missing and must be relinked", r.name)),
            Some(d) => {
                total += d.len() as u64;
                if total > max_total {
                    return Err(IoError::TooLarge(format!("more than {} MiB when unpacked", max_total >> 20)));
                }
                let check = Resource::new("", None, d);
                if r.sha256.is_empty() || check.sha256 == r.sha256 {
                    r.sha256 = check.sha256;
                    r.bytes = check.bytes;
                } else {
                    warnings.push(format!("the resource '{}' does not match its checksum and must be relinked", r.name));
                }
            }
        }
        tick(progress, 0.4 + 0.6 * (i + 1) as f64 / n as f64)?;
    }
    Ok(Loaded { project, warnings })
}
pub fn load_bytes(bytes: &[u8]) -> Result<Loaded> {
    load_bytes_with(bytes, &mut |_| true)
}
pub fn load_bytes_with(bytes: &[u8], progress: &mut Progress<'_>) -> Result<Loaded> {
    unpack(bytes, (MAX_JSON, MAX_RESOURCE, MAX_TOTAL), progress)
}
pub fn load(path: &Path) -> Result<Loaded> {
    load_with(path, &mut |_| true)
}
pub fn load_with(path: &Path, progress: &mut Progress<'_>) -> Result<Loaded> {
    let bytes = std::fs::read(path).map_err(|source| IoError::File { action: "read", path: path.into(), source })?;
    load_bytes_with(&bytes, progress)
}
/// Supply the content of a resource again, for example after it went missing. Different content
/// than before is accepted and becomes the new reference; the result tells whether it is identical.
pub fn relink(p: &mut Project, id: ResourceId, bytes: Vec<u8>) -> Result<bool> {
    if bytes.is_empty() {
        return Err(IoError::Invalid("the chosen file is empty".into()));
    }
    let r = p.resources.get_mut(&id).ok_or_else(|| IoError::Invalid("the resource no longer exists".into()))?;
    let new = Resource::new(r.name.clone(), r.source_path.clone(), bytes);
    let same = new.sha256 == r.sha256;
    *r = new;
    Ok(same)
}

/// Recovery snapshots in a folder of their own. Originals are never written.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Autosave {
    pub dir: PathBuf,
    /// Newest snapshots kept for each project.
    pub keep: usize,
}
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Recoverable {
    pub path: PathBuf,
    pub original: Option<PathBuf>,
    pub saved_at_ms: u64,
    pub project: ProjectId,
    pub name: String,
}
const SNAPSHOT_EXT: &str = "taglio-autosave";
impl Autosave {
    pub fn new(dir: impl Into<PathBuf>, keep: usize) -> Self {
        Self { dir: dir.into(), keep: keep.max(1) }
    }
    /// Write a snapshot, then drop the oldest ones of the same project beyond the limit.
    pub fn snapshot(&self, p: &Project, original: Option<&Path>, now_ms: u64) -> Result<PathBuf> {
        let info = AutosaveInfo { original: original.map(Into::into), saved_at_ms: now_ms };
        let bytes = pack(p, Some(info), &mut |_| true)?;
        std::fs::create_dir_all(&self.dir).map_err(|source| IoError::File { action: "create", path: self.dir.clone(), source })?;
        // The extension differs from that of projects, so a snapshot can never replace one.
        let path = self.dir.join(format!("{}-{now_ms:015}.{SNAPSHOT_EXT}", p.id));
        atomic::write(&path, &bytes)?;
        let old: Vec<PathBuf> = self.files(Some(p.id))?.into_iter().map(|f| f.2).collect();
        for f in old.iter().take(old.len().saturating_sub(self.keep)) {
            self.remove(f)?;
        }
        Ok(path)
    }
    /// Snapshot files as (time, project, path), oldest first.
    fn files(&self, only: Option<ProjectId>) -> Result<Vec<(u64, ProjectId, PathBuf)>> {
        let fail = |source| IoError::File { action: "read", path: self.dir.clone(), source };
        let list = match std::fs::read_dir(&self.dir) {
            Ok(l) => l,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(vec![]),
            Err(e) => return Err(fail(e)),
        };
        let mut v = vec![];
        for e in list {
            let path = e.map_err(fail)?.path();
            let parsed = path.file_name().and_then(|n| n.to_str()).and_then(|n| {
                let (id, t) = n.strip_suffix(SNAPSHOT_EXT)?.strip_suffix('.')?.rsplit_once('-')?;
                let id: ProjectId = serde_json::from_value(Value::String(id.into())).ok()?;
                Some((t.parse::<u64>().ok()?, id))
            });
            if let Some((t, id)) = parsed.filter(|(_, id)| only.is_none_or(|o| o == *id)) {
                v.push((t, id, path));
            }
        }
        v.sort();
        Ok(v)
    }
    /// Snapshots that can be opened, newest first. Damaged ones are left out.
    pub fn list(&self) -> Result<Vec<Recoverable>> {
        let mut out = vec![];
        for (_, project, path) in self.files(None)?.into_iter().rev() {
            let Ok(bytes) = std::fs::read(&path) else { continue };
            let Ok(mut z) = open(&bytes) else { continue };
            let Some(info) = manifest(&mut z).ok().and_then(|m| m.autosave) else { continue };
            let Ok(Some(json)) = entry(&mut z, "project.json", MAX_JSON) else { continue };
            #[derive(Deserialize)]
            struct Head {
                #[serde(default)]
                name: String,
            }
            if json_depth(&json) > MAX_DEPTH {
                continue;
            }
            let Ok(head) = serde_json::from_slice::<Head>(&json) else { continue };
            out.push(Recoverable { path, original: info.original, saved_at_ms: info.saved_at_ms, project, name: head.name });
        }
        Ok(out)
    }
    /// Delete one snapshot. Files outside the folder are refused.
    pub fn remove(&self, path: &Path) -> Result<()> {
        if path.parent() != Some(&*self.dir) || path.extension().is_none_or(|e| e != SNAPSHOT_EXT) {
            return Err(IoError::Invalid(format!("'{}' is not a recovery snapshot", path.display())));
        }
        std::fs::remove_file(path).map_err(|source| IoError::File { action: "delete", path: path.into(), source })
    }
    /// Delete all snapshots of a project, after it was saved or closed on purpose.
    pub fn clear(&self, id: ProjectId) -> Result<()> {
        self.files(Some(id))?.iter().try_for_each(|f| self.remove(&f.2))
    }
}

pub struct Native;
impl Translator for Native {
    fn info(&self) -> FormatInfo {
        FormatInfo {
            id: "taglio",
            name: "Taglio project",
            extensions: &["taglio"],
            read: Support::Full,
            write: Support::Full,
            geometry: "exact",
            text: "editable",
            images: "original files embedded",
            colors: "exact",
            units: "millimetres",
        }
    }
    fn detect(&self, b: &[u8]) -> Match {
        if !b.starts_with(b"PK\x03\x04") {
            Match::No
        } else if open(b).is_ok_and(|mut z| z.by_name("manifest.json").is_ok()) {
            Match::Sure
        } else {
            Match::No
        }
    }
    fn import(&self, bytes: &[u8], _: &ImportOptions, progress: &mut Progress<'_>) -> Result<Imported> {
        let l = load_bytes_with(bytes, progress)?;
        let mut n = 0;
        l.project.shapes.iter().for_each(|s| s.walk(&mut |_| n += 1));
        let counts = [("shapes", n), ("operations", l.project.operations.len()), ("resources", l.project.resources.len())];
        let counts = counts.into_iter().map(|(k, v)| (k.into(), v)).collect();
        Ok(Imported { project: l.project, report: ConversionReport { format: "taglio".into(), warnings: l.warnings, counts } })
    }
    fn export(&self, p: &Project, _: &Resolver<'_>, o: &ExportOptions, progress: &mut Progress<'_>) -> Result<Exported> {
        let mut part;
        let p = match &o.only {
            None => p,
            Some(ids) => {
                part = p.clone();
                part.shapes.retain(|s| ids.contains(&s.id));
                let used = part.used_resources();
                part.resources.retain(|k, _| used.contains(k));
                &part
            }
        };
        let missing = p
            .missing_resources()
            .iter()
            .map(|(_, r)| format!("the resource '{}' is missing and was saved as a link only", r.name))
            .collect();
        let bytes = pack(p, None, progress)?;
        Ok(Exported {
            bytes,
            report: ConversionReport {
                format: "taglio".into(),
                warnings: missing,
                counts: BTreeMap::from([("shapes".into(), p.shapes.len())]),
            },
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn limits_apply_to_the_unpacked_size() {
        let mut p = Project::new(10., 10.);
        p.add_resource(Resource::new("zeros", None, vec![0; 3 << 20]));
        let b = save_bytes(&p).unwrap();
        assert!(b.len() < 100_000, "highly compressible: {}", b.len());
        for limits in [(100, 1 << 30, 1 << 30), (1 << 20, 1 << 20, 1 << 30), (1 << 20, 1 << 30, 1 << 20)] {
            assert!(matches!(unpack(&b, limits, &mut |_| true), Err(IoError::TooLarge(_))), "{limits:?}");
        }
        assert_eq!(unpack(&b, (1 << 20, 4 << 20, 8 << 20), &mut |_| true).unwrap().project, p);
    }
    #[test]
    fn depth_ignores_strings() {
        assert_eq!(json_depth(br#"{"a":["[[[\"[[",{}]}"#), 3);
    }
}
