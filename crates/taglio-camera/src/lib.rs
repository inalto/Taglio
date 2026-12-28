//! Camera capture, lens calibration, workspace alignment, stitching and print-and-cut.
//!
//! Pixel coordinates have their origin at the centre of the top-left pixel, +X right, +Y **down**.
//! Workspace coordinates are millimetres with +Y up. Images are stored with row 0 at the top.
// `!(x > 0.0)` is written on purpose: unlike `x <= 0.0` it also refuses NaN.
#![allow(clippy::neg_cmp_op_on_partial_ord)]
pub mod align;
pub mod calibrate;
pub mod detect;
pub mod external;
pub mod frame;
pub mod http;
mod linalg;
pub mod model;
pub mod pattern;
pub mod print_and_cut;
pub mod source;
pub mod stitch;

pub use align::{AlignOptions, Alignment, HeadAlignment, HeadObservation, MarkerLayout, Rectifier, rectify};
pub use calibrate::{Calibration, CalibrationOptions, UndistortMap, Validity, View, calibrate};
pub use detect::{detect_markers, detect_pattern, refine_marker};
pub use external::{CaptureCommand, ExternalCamera, Platform};
pub use frame::{Frame, Rgba};
pub use http::HttpCamera;
pub use model::{Intrinsics, LensModel, Pose};
pub use pattern::{PatternKind, PatternSpec};
pub use print_and_cut::{PrintAndCutFit, PrintAndCutOptions, print_and_cut};
pub use source::{CameraInfo, CameraKind, CameraSource, FileCamera, SyntheticCamera};
pub use stitch::{StitchOptions, Stitched, Tile, stitch};

#[derive(Debug, Clone, PartialEq, thiserror::Error)]
pub enum CameraError {
    #[error("no camera is open; choose one from the list first")]
    NotOpen,
    #[error("camera '{0}' was not found; refresh the list and check that it is connected")]
    NoSuchCamera(String),
    #[error("{0}")]
    Io(String),
    #[error("the camera did not answer within {0} ms; check the connection or raise the timeout")]
    Timeout(u64),
    #[error("the camera sent more than {0} bytes; lower its resolution or raise the size limit")]
    TooLarge(usize),
    #[error("the picture could not be decoded: {0}")]
    Decode(String),
    #[error("'{program}' could not be found. {remedy}")]
    ProgramMissing { program: String, remedy: String },
    #[error("the capture command failed: {0}")]
    CommandFailed(String),
    #[error("invalid value: {0}")]
    Invalid(String),
    #[error("not supported: {0}")]
    Unsupported(String),
    #[error("pattern not found: {0}")]
    NotFound(String),
    #[error("calibration failed: {0}")]
    Calibration(String),
    #[error("alignment rejected: {0}")]
    Alignment(String),
    #[error("the calibration does not fit this camera: {0}")]
    Mismatch(String),
    #[error("stitching failed: {0}")]
    Stitch(String),
    #[error("print and cut: {0}")]
    PrintAndCut(String),
    #[error("cancelled")]
    Cancelled,
}
pub type Result<T> = std::result::Result<T, CameraError>;

/// Parse versioned JSON; every persisted type of this crate carries `version: 1`.
fn from_json<T: serde::de::DeserializeOwned>(text: &str, what: &str) -> Result<T> {
    let v: serde_json::Value = serde_json::from_str(text).map_err(|e| CameraError::Invalid(format!("this is not a {what} file: {e}")))?;
    match v.get("version").and_then(|v| v.as_u64()) {
        Some(1) => serde_json::from_value(v).map_err(|e| CameraError::Invalid(format!("the {what} file is damaged: {e}"))),
        Some(n) => Err(CameraError::Unsupported(format!("{what} format version {n}; update Taglio"))),
        None => Err(CameraError::Invalid(format!("this is not a {what} file: the version is missing"))),
    }
}
fn to_json<T: serde::Serialize>(v: &T) -> Result<String> {
    serde_json::to_string_pretty(v).map_err(|e| CameraError::Io(e.to_string()))
}
