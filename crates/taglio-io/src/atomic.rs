//! Writing files so that readers see either the old or the complete new content.
use crate::{IoError, Result};
use std::io::Write;
use std::path::{Path, PathBuf};

fn folder(path: &Path) -> &Path {
    path.parent().filter(|p| !p.as_os_str().is_empty()).unwrap_or(Path::new("."))
}
fn staged(path: &Path, bytes: &[u8]) -> Result<tempfile::NamedTempFile> {
    let fail = |source| IoError::File { action: "write", path: path.into(), source };
    let mut b = tempfile::Builder::new();
    b.prefix(".taglio-").suffix(".tmp");
    #[cfg(unix)]
    {
        // Temporary files default to 0600; a new document should follow the usual umask.
        use std::os::unix::fs::PermissionsExt;
        let mode = std::fs::metadata(path).map(|m| m.permissions().mode()).unwrap_or(0o666);
        b.permissions(std::fs::Permissions::from_mode(mode));
    }
    let mut f = b.tempfile_in(folder(path)).map_err(fail)?;
    f.write_all(bytes).and_then(|_| f.flush()).and_then(|_| f.as_file().sync_all()).map_err(fail)?;
    Ok(f)
}
fn commit(f: tempfile::NamedTempFile, path: &Path) -> Result<()> {
    f.persist(path).map_err(|e| IoError::File { action: "write", path: path.into(), source: e.error })?;
    // Make the rename itself durable where directories can be synced.
    #[cfg(unix)]
    if let Ok(d) = std::fs::File::open(folder(path)) {
        let _ = d.sync_all();
    }
    Ok(())
}
/// Replace `path` by `bytes` in one step.
pub fn write(path: &Path, bytes: &[u8]) -> Result<()> {
    commit(staged(path, bytes)?, path)
}
/// Path of the previous version kept by [`write_with_backup`].
pub fn backup_path(path: &Path) -> PathBuf {
    let mut s = path.as_os_str().to_owned();
    s.push(".bak");
    s.into()
}
/// Like [`write`], keeping the previous content as `<name>.bak`. `path` exists at every moment.
pub fn write_with_backup(path: &Path, bytes: &[u8]) -> Result<()> {
    let new = staged(path, bytes)?;
    match std::fs::read(path) {
        Ok(old) => write(&backup_path(path), &old)?,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
        Err(source) => return Err(IoError::File { action: "back up", path: path.into(), source }),
    }
    commit(new, path)
}
