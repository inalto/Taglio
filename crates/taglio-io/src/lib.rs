//! Reading and writing files: the native `.taglio` container and the interchange formats.
//!
//! Every translator reports what it could not carry over. Exports are built completely in memory
//! and written atomically, so a failed export never leaves a partial file behind.
pub mod atomic;
pub mod dxf;
pub mod gcode;
pub mod hpgl;
pub mod native;
pub mod pdf;
pub mod raster;
pub mod svg;
pub mod unsupported;

mod arcs;
mod build;
mod emit;
mod nurbs;
mod pen;

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use taglio_document::resolve::Resolver;
use taglio_document::{Project, ShapeId};

/// Progress 0..=1; return `false` to cancel.
pub type Progress<'a> = dyn FnMut(f64) -> bool + 'a;

/// Files above this size are refused by the interchange importers.
pub const MAX_INPUT_BYTES: u64 = 1 << 30;

#[derive(Debug, thiserror::Error)]
pub enum IoError {
    #[error("cannot {action} '{}': {source}", path.display())]
    File { action: &'static str, path: PathBuf, source: std::io::Error },
    #[error("{format} is not supported: {reason}")]
    Unsupported { format: String, reason: String },
    #[error("this is not a valid {format} file: {detail}")]
    Malformed { format: &'static str, detail: String },
    #[error("the file is encrypted. Remove the password in the application that created it, then import it again")]
    Encrypted,
    #[error("the file was written by a newer Taglio (file schema {found}, this version reads up to {supported}). Update Taglio to open it")]
    NewerVersion { found: u64, supported: u32 },
    #[error("the file exceeds a safety limit: {0}")]
    TooLarge(String),
    #[error("'{shape}' cannot be converted to outlines: {reason}")]
    Outline { shape: String, reason: String },
    #[error("{0}")]
    Invalid(String),
    #[error("cancelled")]
    Cancelled,
}
pub type Result<T> = std::result::Result<T, IoError>;

pub(crate) fn malformed(format: &'static str, detail: impl std::fmt::Display) -> IoError {
    IoError::Malformed { format, detail: detail.to_string() }
}
/// Report progress and turn a cancel request into an error.
pub(crate) fn tick(progress: &mut Progress<'_>, at: f64) -> Result<()> {
    if progress(at.clamp(0.0, 1.0)) { Ok(()) } else { Err(IoError::Cancelled) }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Support {
    Full,
    /// Works, with the stated limits.
    Partial(&'static str),
    /// Refused, for the stated reason.
    Unsupported(&'static str),
}
impl Support {
    pub fn is_available(self) -> bool {
        !matches!(self, Self::Unsupported(_))
    }
}

/// Capabilities and fidelity of one format, for the user interface and documentation.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct FormatInfo {
    pub id: &'static str,
    pub name: &'static str,
    /// Lower case, without the dot. The first one is used for new files.
    pub extensions: &'static [&'static str],
    pub read: Support,
    pub write: Support,
    pub geometry: &'static str,
    pub text: &'static str,
    pub images: &'static str,
    pub colors: &'static str,
    pub units: &'static str,
}

#[derive(Debug, Clone, PartialEq)]
pub struct ImportOptions {
    /// Millimetres per drawing unit when the file does not state its unit (DXF without
    /// `$INSUNITS`). Formats with a defined unit ignore it.
    pub unit_mm: f64,
    /// Largest deviation when a curve has to be approximated, in millimetres.
    pub tolerance: f64,
    /// Scale the result uniformly to this overall width in millimetres.
    pub target_width: Option<f64>,
    /// One-based page of multi-page documents.
    pub page: u32,
    /// Resolution assumed for images that do not state one.
    pub default_dpi: f64,
    /// Join open DXF entities of one layer whose ends touch.
    pub join: bool,
    /// Spindle value that means 100 % power in G-code.
    pub gcode_max_s: f64,
    /// Convert SVG text with the installed fonts.
    pub system_fonts: bool,
    /// File name, used for detection and to name image resources.
    pub file_name: Option<String>,
    /// Where the file came from. Images linked by an SVG are only read from this folder or below.
    pub source_path: Option<PathBuf>,
}
impl Default for ImportOptions {
    fn default() -> Self {
        Self {
            unit_mm: 1.0,
            tolerance: 0.01,
            target_width: None,
            page: 1,
            default_dpi: 96.0,
            join: true,
            gcode_max_s: 1000.0,
            system_fonts: true,
            file_name: None,
            source_path: None,
        }
    }
}
impl ImportOptions {
    fn check(&self) -> Result<()> {
        let pos = |v: f64| v.is_finite() && v > 0.0;
        for (ok, what) in [
            (pos(self.unit_mm), "the drawing unit"),
            (pos(self.tolerance), "the tolerance"),
            (self.target_width.is_none_or(pos), "the target width"),
            (pos(self.default_dpi), "the image resolution"),
            (pos(self.gcode_max_s), "the maximum S value"),
            (self.page > 0, "the page number"),
        ] {
            if !ok {
                return Err(IoError::Invalid(format!("{what} must be greater than zero")));
            }
        }
        Ok(())
    }
}

/// How cubic curves are written to DXF.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum DxfCurves {
    /// Exact cubic `SPLINE` entities.
    #[default]
    Splines,
    /// `LWPOLYLINE`s within the tolerance, for readers without spline support.
    Polylines,
}

#[derive(Debug, Clone, PartialEq)]
pub struct ExportOptions {
    /// Largest deviation where curves must be flattened, in millimetres.
    pub tolerance: f64,
    /// Only these top-level shapes; `None` exports everything visible.
    pub only: Option<Vec<ShapeId>>,
    pub dxf_curves: DxfCurves,
}
impl Default for ExportOptions {
    fn default() -> Self {
        Self { tolerance: 0.01, only: None, dxf_curves: DxfCurves::Splines }
    }
}

/// What happened during a conversion.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct ConversionReport {
    /// Translator that did the work.
    pub format: String,
    pub warnings: Vec<String>,
    /// Number of converted things by kind, such as `paths` or `images`.
    pub counts: BTreeMap<String, usize>,
}
impl ConversionReport {
    pub fn count(&self, what: &str) -> usize {
        self.counts.get(what).copied().unwrap_or(0)
    }
}
#[derive(Debug, Clone, PartialEq)]
pub struct Imported {
    /// A fragment: shapes with their operations and resources, ready to be merged.
    pub project: Project,
    pub report: ConversionReport,
}
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Exported {
    pub bytes: Vec<u8>,
    pub report: ConversionReport,
}

/// Confidence of content detection.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum Match {
    No,
    Maybe,
    Sure,
}

pub trait Translator: Send + Sync {
    fn info(&self) -> FormatInfo;
    /// Judge the content only, without the file name.
    fn detect(&self, bytes: &[u8]) -> Match;
    fn import(&self, bytes: &[u8], options: &ImportOptions, progress: &mut Progress<'_>) -> Result<Imported>;
    /// Build the complete file in memory. `resolver` supplies the outlines of text and codes.
    fn export(&self, project: &Project, resolver: &Resolver<'_>, options: &ExportOptions, progress: &mut Progress<'_>) -> Result<Exported>;
}

/// All known formats, including the ones that are refused with an explanation.
pub fn registry() -> Vec<Box<dyn Translator>> {
    let mut v: Vec<Box<dyn Translator>> = vec![
        Box::new(native::Native),
        Box::new(svg::Svg),
        Box::new(dxf::Dxf),
        Box::new(pdf::Pdf),
        Box::new(pdf::Ai),
        Box::new(hpgl::Hpgl),
        Box::new(gcode::Gcode),
        Box::new(raster::Raster),
    ];
    v.extend(unsupported::all());
    v
}
fn extension(name: &Path) -> String {
    name.extension().map(|e| e.to_string_lossy().to_lowercase()).unwrap_or_default()
}
/// Translator for a file, judged by content first and by extension where content is ambiguous.
pub fn detect(name: Option<&Path>, bytes: &[u8]) -> Option<Box<dyn Translator>> {
    let ext = name.map(extension).unwrap_or_default();
    let has_ext = |t: &dyn Translator| t.info().extensions.contains(&ext.as_str());
    let mut all = registry();
    // A format known to be unsupported stays so whatever its content resembles.
    if let Some(i) = all.iter().position(|t| has_ext(&**t) && !t.info().read.is_available()) {
        return Some(all.swap_remove(i));
    }
    let score = |t: &dyn Translator| match (t.detect(bytes), has_ext(t)) {
        (Match::Sure, true) => 5,
        (Match::Sure, false) => 4,
        (Match::Maybe, true) => 3,
        // Let the translator say what is wrong with the content.
        (Match::No, true) => 2,
        (Match::Maybe, false) => 1,
        (Match::No, false) => 0,
    };
    let mut best: Option<(i32, usize)> = None;
    for (i, t) in all.iter().enumerate() {
        let s = score(&**t);
        if s > 0 && best.is_none_or(|b| s > b.0) {
            best = Some((s, i));
        }
    }
    best.map(|(_, i)| all.swap_remove(i))
}
/// Translator by identifier or file extension.
pub fn translator(id_or_extension: &str) -> Option<Box<dyn Translator>> {
    let k = id_or_extension.to_lowercase();
    let mut all = registry();
    let i = all.iter().position(|t| t.info().id == k).or_else(|| all.iter().position(|t| t.info().extensions.contains(&k.as_str())))?;
    Some(all.swap_remove(i))
}

/// Import bytes, detecting the format from the content and `options.file_name`.
pub fn import_bytes(bytes: &[u8], options: &ImportOptions, progress: &mut Progress<'_>) -> Result<Imported> {
    options.check()?;
    if bytes.is_empty() {
        return Err(IoError::Invalid("the file is empty".into()));
    }
    if bytes.len() as u64 > MAX_INPUT_BYTES {
        return Err(IoError::TooLarge(format!("{} MiB, the limit is {} MiB", bytes.len() >> 20, MAX_INPUT_BYTES >> 20)));
    }
    let name = options.file_name.as_deref().map(Path::new).or(options.source_path.as_deref());
    let t = detect(name, bytes).ok_or_else(|| IoError::Unsupported {
        format: name.map_or("this file".into(), |n| format!("'{}'", n.display())),
        reason: "the format was not recognised from its content or extension".into(),
    })?;
    let info = t.info();
    let mut out = t.import(bytes, options, progress)?;
    if let Some(ext) = name.map(extension).filter(|e| !e.is_empty() && !info.extensions.contains(&e.as_str())) {
        out.report.warnings.insert(0, format!("the extension is .{ext} but the content is {}; it was read as {}", info.name, info.name));
    }
    if let Some(w) = options.target_width {
        build::scale_to_width(&mut out.project, w)?;
    }
    tick(progress, 1.0)?;
    Ok(out)
}
/// Import a file.
pub fn import(path: &Path, options: &ImportOptions, progress: &mut Progress<'_>) -> Result<Imported> {
    let fail = |source| IoError::File { action: "read", path: path.into(), source };
    let len = std::fs::metadata(path).map_err(fail)?.len();
    if len > MAX_INPUT_BYTES {
        return Err(IoError::TooLarge(format!("{} MiB, the limit is {} MiB", len >> 20, MAX_INPUT_BYTES >> 20)));
    }
    let bytes = std::fs::read(path).map_err(fail)?;
    let mut o = options.clone();
    o.source_path.get_or_insert_with(|| path.into());
    if o.file_name.is_none() {
        o.file_name = path.file_name().map(|n| n.to_string_lossy().into_owned());
    }
    import_bytes(&bytes, &o, progress)
}
/// Export to a file; the format follows the extension. Nothing is written unless everything worked.
pub fn export(
    path: &Path,
    project: &Project,
    resolver: &Resolver<'_>,
    options: &ExportOptions,
    progress: &mut Progress<'_>,
) -> Result<ConversionReport> {
    let ext = extension(path);
    let t = translator(&ext).ok_or_else(|| IoError::Unsupported {
        format: format!("'.{ext}'"),
        reason: "no exporter exists for this extension. Choose SVG, DXF, PDF, AI or PLT".into(),
    })?;
    if let Support::Unsupported(reason) = t.info().write {
        return Err(IoError::Unsupported { format: format!("writing {}", t.info().name), reason: reason.into() });
    }
    let out = t.export(project, resolver, options, progress)?;
    tick(progress, 1.0)?;
    atomic::write(path, &out.bytes)?;
    Ok(out.report)
}
