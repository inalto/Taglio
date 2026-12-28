//! PDF, and Illustrator files that contain a PDF.
mod color;
mod images;
mod lex;
mod read;
mod write;

use crate::*;

const PT_MM: f64 = 25.4 / 72.0;
/// Limit for a single unpacked stream.
const MAX_STREAM: usize = 512 << 20;

fn is_pdf(b: &[u8]) -> bool {
    b[..b.len().min(1024)].windows(5).any(|w| w == b"%PDF-")
}
const GEOMETRY: &str = "curves are kept, circles become arcs";
const TEXT: &str = "not read (convert it to outlines first); written as paths";
const IMAGES: &str = "gray, RGB and CMYK images are embedded";
const COLORS: &str = "one operation per colour; CMYK and spot colours are converted to RGB";
const UNITS: &str = "exact physical size, one page";

pub struct Pdf;
impl Translator for Pdf {
    fn info(&self) -> FormatInfo {
        FormatInfo {
            id: "pdf",
            name: "PDF",
            extensions: &["pdf"],
            read: Support::Partial("vector artwork and images of one page; text, clipping, shadings and transparency are not applied"),
            write: Support::Full,
            geometry: GEOMETRY,
            text: TEXT,
            images: IMAGES,
            colors: COLORS,
            units: UNITS,
        }
    }
    fn detect(&self, b: &[u8]) -> Match {
        if is_pdf(b) { Match::Sure } else { Match::No }
    }
    fn import(&self, bytes: &[u8], o: &ImportOptions, progress: &mut Progress<'_>) -> Result<Imported> {
        read::import(bytes, o, "pdf", progress)
    }
    fn export(&self, p: &Project, r: &Resolver<'_>, o: &ExportOptions, progress: &mut Progress<'_>) -> Result<Exported> {
        write::export(p, r, o, "pdf", progress)
    }
}

pub struct Ai;
impl Translator for Ai {
    fn info(&self) -> FormatInfo {
        FormatInfo {
            id: "ai",
            name: "AI (PDF compatible)",
            extensions: &["ai"],
            read: Support::Partial("only files saved with \"Create PDF Compatible File\"; the PDF part is read with the limits of PDF"),
            write: Support::Partial("a PDF file that Illustrator opens, without Illustrator's own editing data"),
            geometry: GEOMETRY,
            text: TEXT,
            images: IMAGES,
            colors: COLORS,
            units: UNITS,
        }
    }
    fn detect(&self, b: &[u8]) -> Match {
        if is_pdf(b) || is_postscript(b) { Match::Sure } else { Match::No }
    }
    fn import(&self, bytes: &[u8], o: &ImportOptions, progress: &mut Progress<'_>) -> Result<Imported> {
        if !is_pdf(bytes) && is_postscript(bytes) {
            return Err(IoError::Unsupported {
                format: "this PostScript-based Illustrator file".into(),
                reason: "it contains no PDF part. Open it in Illustrator and save it again as AI version 9 or later with \"Create PDF Compatible File\" switched on, or save it as SVG or PDF".into(),
            });
        }
        read::import(bytes, o, "ai", progress)
    }
    fn export(&self, p: &Project, r: &Resolver<'_>, o: &ExportOptions, progress: &mut Progress<'_>) -> Result<Exported> {
        write::export(p, r, o, "ai", progress)
    }
}
fn is_postscript(b: &[u8]) -> bool {
    // Some files start with a binary preview header that contains the PostScript later on.
    b.starts_with(b"%!PS") || b.starts_with(b"\xC5\xD0\xD3\xC6")
}
