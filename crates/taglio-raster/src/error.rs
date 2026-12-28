#[derive(Debug, thiserror::Error, Clone, PartialEq)]
pub enum RasterError {
    #[error("cancelled")]
    Cancelled,
    #[error("the file is not an image format Taglio can read (PNG, JPEG, BMP, TIFF, TGA, GIF, WebP)")]
    UnknownFormat,
    #[error("the image could not be read: {0}")]
    Decode(String),
    #[error(
        "the image is {width} x {height} pixels, over the limit of {limit_megapixels} megapixels. Scale it down first or raise the limit"
    )]
    TooLarge { width: u32, height: u32, limit_megapixels: f64 },
    #[error("the raster area is empty ({cols} x {rows} cells, {width_mm} x {height_mm} mm)")]
    EmptyTarget { cols: usize, rows: usize, width_mm: f64, height_mm: f64 },
    #[error("a raster of {cols} x {rows} cells is too large. Use a wider line interval or a smaller size")]
    TargetTooLarge { cols: usize, rows: usize },
    #[error("not enough memory for {0} bytes. Close other documents or lower the resolution")]
    OutOfMemory(usize),
    #[error("invalid setting: {0}")]
    InvalidSetting(String),
    #[error("{0} open path(s) cannot be filled. Close them first")]
    OpenPaths(usize),
    #[error("there is no geometry to rasterize")]
    EmptyPath,
    #[error("the 3D model could not be read: {0}")]
    Model(String),
    #[error("the image presets could not be read: {0}")]
    Preset(String),
    #[error("the image could not be written: {0}")]
    Encode(String),
}
pub type Result<T> = std::result::Result<T, RasterError>;

pub(crate) fn in_range(name: &str, v: f64, lo: f64, hi: f64) -> Result<()> {
    if v.is_finite() && (lo..=hi).contains(&v) {
        Ok(())
    } else {
        Err(RasterError::InvalidSetting(format!("{name} must be between {lo} and {hi}, got {v}")))
    }
}
/// Zeroed buffer that reports exhaustion instead of aborting.
pub(crate) fn alloc<T: Clone + Default>(n: usize) -> Result<Vec<T>> {
    let mut v = Vec::new();
    v.try_reserve_exact(n).map_err(|_| RasterError::OutOfMemory(n.saturating_mul(size_of::<T>())))?;
    v.resize(n, T::default());
    Ok(v)
}
