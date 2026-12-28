//! Named image settings exchanged as versioned JSON.
use crate::{RasterError, Result, validate_settings};
use serde::{Deserialize, Serialize};
use taglio_document::ImageSettings;

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ImagePreset {
    pub name: String,
    pub settings: ImageSettings,
}
const FORMAT: &str = "taglio-image-presets";
const VERSION: u32 = 1;
#[derive(Serialize, Deserialize)]
struct Header {
    format: String,
    version: u32,
}
#[derive(Serialize, Deserialize)]
struct File {
    #[serde(flatten)]
    header: Header,
    presets: Vec<ImagePreset>,
}
pub fn export_presets(presets: &[ImagePreset]) -> Result<String> {
    check(presets)?;
    let f = File { header: Header { format: FORMAT.into(), version: VERSION }, presets: presets.to_vec() };
    serde_json::to_string_pretty(&f).map_err(|e| RasterError::Preset(e.to_string()))
}
pub fn import_presets(json: &str) -> Result<Vec<ImagePreset>> {
    let err = |e: serde_json::Error| RasterError::Preset(e.to_string());
    // The header comes first so that a newer layout is reported as such.
    let h: Header = serde_json::from_str(json).map_err(err)?;
    if h.format != FORMAT {
        return Err(RasterError::Preset(format!("this is a \"{}\" file, not image presets", h.format)));
    }
    if h.version != VERSION {
        return Err(RasterError::Preset(format!("version {} is not supported (expected {VERSION}). Update Taglio", h.version)));
    }
    let f: File = serde_json::from_str(json).map_err(err)?;
    check(&f.presets)?;
    Ok(f.presets)
}
fn check(p: &[ImagePreset]) -> Result<()> {
    for p in p {
        if p.name.trim().is_empty() {
            return Err(RasterError::Preset("a preset has no name".into()));
        }
        validate_settings(&p.settings).map_err(|e| RasterError::Preset(format!("\"{}\": {e}", p.name)))?;
    }
    Ok(())
}
