//! Small zip containers held in memory, with limits against hostile files.
use crate::{LibraryError, Result};
use std::collections::BTreeMap;
use std::io::{Cursor, Read, Write};
use zip::{CompressionMethod, ZipArchive, ZipWriter, write::SimpleFileOptions};

const MAX_ENTRIES: usize = 100_000;
/// Total unpacked size.
pub const MAX_TOTAL: u64 = 2 << 30;

pub fn pack<'a>(entries: impl IntoIterator<Item = (String, &'a [u8])>) -> Result<Vec<u8>> {
    let bad = |e: &dyn std::fmt::Display| LibraryError::Invalid(format!("cannot build the archive: {e}"));
    let mut z = ZipWriter::new(Cursor::new(vec![]));
    for (name, bytes) in entries {
        // Compressed formats only grow when deflated again.
        let packed = bytes.starts_with(b"\x89PNG") || bytes.starts_with(b"\xff\xd8\xff") || bytes.starts_with(b"PK\x03\x04");
        let method = if packed { CompressionMethod::Stored } else { CompressionMethod::Deflated };
        // A fixed date keeps the output reproducible.
        let o = SimpleFileOptions::default().compression_method(method).last_modified_time(zip::DateTime::default());
        z.start_file(name, o).map_err(|e| bad(&e))?;
        z.write_all(bytes).map_err(|e| bad(&e))?;
    }
    Ok(z.finish().map_err(|e| bad(&e))?.into_inner())
}
/// All files by name. Names are only used as keys and never as paths.
pub fn unpack(bytes: &[u8], what: &str) -> Result<BTreeMap<String, Vec<u8>>> {
    unpack_limited(bytes, what, MAX_TOTAL)
}
fn unpack_limited(bytes: &[u8], what: &str, limit: u64) -> Result<BTreeMap<String, Vec<u8>>> {
    let bad = |e: &dyn std::fmt::Display| LibraryError::corrupt(what, e);
    let mut z = ZipArchive::new(Cursor::new(bytes)).map_err(|e| bad(&e))?;
    if z.len() > MAX_ENTRIES {
        return Err(bad(&"it has too many entries"));
    }
    let mut left = limit;
    let mut out = BTreeMap::new();
    for i in 0..z.len() {
        let f = z.by_index(i).map_err(|e| bad(&e))?;
        if f.is_dir() {
            continue;
        }
        let name = f.name().map_err(|e| bad(&e))?.into_owned();
        let mut v = vec![];
        // The declared size is not trusted.
        f.take(left + 1).read_to_end(&mut v).map_err(|e| bad(&e))?;
        left = left.checked_sub(v.len() as u64).ok_or_else(|| bad(&"it unpacks to more data than allowed"))?;
        out.insert(name, v);
    }
    Ok(out)
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn round_trip_and_bomb() {
        let big = vec![0u8; 1 << 20];
        let z = pack([("a/b.bin".to_owned(), &big[..]), ("c".to_owned(), b"x")]).unwrap();
        assert!(z.len() < 10_000);
        assert_eq!(unpack(&z, "t").unwrap()["a/b.bin"], big);
        assert!(unpack_limited(&z, "t", 1000).is_err());
        assert!(unpack(&z[..z.len() / 2], "t").is_err());
    }
}
