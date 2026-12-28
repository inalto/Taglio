//! Bitmaps and reliefs: decoding, tone, dithering, depth slices, tracing and vector rasterizing.
mod decode;
mod dither;
mod error;
mod export;
mod mesh;
mod par;
mod preset;
mod render;
mod trace;
mod vector;

pub use decode::{DecodeLimits, DecodedImage, Gray, ImageCache, ImageInfo, decode, decode_with, inspect};
pub use dither::{dither, slice_pass};
pub use error::{RasterError, Result};
pub use export::{Preview, encode_png, preview_rgba, thumbnail_rgba};
pub use mesh::{Mesh, mesh_wireframe, parse_stl};
pub use preset::{ImagePreset, export_presets, import_presets};
pub use render::{render_decoded, render_warnings, validate_settings};
pub use trace::{TraceSettings, trace, trace_centerline};
pub use vector::{apply_mask, flatten_mask, rasterize_path};

use par::Progress;
use taglio_document::{ImageSettings, ModelShape};

/// Burn amount per cell: 255 is full burn, 0 is none. Row 0 is the bottom row.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Shade {
    pub width: usize,
    pub height: usize,
    pub data: Vec<u8>,
}
impl Shade {
    pub fn get(&self, col: usize, row_from_bottom: usize) -> u8 {
        self.data[row_from_bottom * self.width + col]
    }
    /// Mean burn, 0..=1.
    pub fn density(&self) -> f64 {
        self.data.iter().map(|v| u64::from(*v)).sum::<u64>() as f64 / 255.0 / self.data.len().max(1) as f64
    }
}

/// Decodes an image and renders it to `cols` x `rows` burn values covering `width_mm` x `height_mm`.
/// Transparent pixels burn nothing. `Grayscale` and `DepthSlices` stay continuous, other modes give 0 or 255.
pub fn render_bitmap(
    bytes: &[u8],
    s: &ImageSettings,
    width_mm: f64,
    height_mm: f64,
    cols: usize,
    rows: usize,
    progress: &mut dyn FnMut(f64) -> bool,
) -> Result<Shade> {
    render::check_target(cols, rows, width_mm, height_mm)?;
    validate_settings(s)?;
    let mut p = Progress::new(progress);
    p.tick(0.0)?;
    let img = decode(bytes)?;
    render::render_with(&img, s, (width_mm, height_mm), cols, rows, &mut p.stage(0.3, 1.0))
}

/// Renders an STL mesh (seen from above, stretched to the shape's size) or a height-map image: 255 is the deepest point,
/// 0 the highest. Cells the mesh does not cover burn nothing. The shape's tone and dither settings apply.
pub fn render_model(bytes: &[u8], m: &ModelShape, cols: usize, rows: usize, progress: &mut dyn FnMut(f64) -> bool) -> Result<Shade> {
    mesh::render_model_with(bytes, m, cols, rows, &mut Progress::new(progress))
}
