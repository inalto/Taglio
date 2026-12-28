//! Project model, undo history and editing commands. No user interface and no device I/O.
//!
//! Coordinates: millimetres, +X right, +Y up, origin at the bottom-left corner of the workspace.
//! A shape's `transform` maps its local coordinates to those of its parent.
pub mod arrange;
pub mod device;
pub mod editor;
pub mod ids;
pub mod operation;
pub mod plan;
pub mod project;
pub mod resolve;
pub mod shape;

pub use editor::{Editor, Selection};
pub use ids::*;
pub use operation::*;
pub use project::*;
pub use shape::*;
pub use taglio_geometry as geometry;

#[derive(Debug, Clone, PartialEq, thiserror::Error)]
pub enum DocumentError {
    #[error("nothing is selected")]
    NothingSelected,
    #[error("select at least {0} shapes")]
    NeedMore(usize),
    #[error("the shape no longer exists")]
    NoSuchShape,
    #[error("the operation no longer exists")]
    NoSuchOperation,
    #[error("'{0}' is locked")]
    Locked(String),
    #[error("{0}")]
    Invalid(String),
    #[error(transparent)]
    Geometry(#[from] taglio_geometry::GeometryError),
}
pub type Result<T> = std::result::Result<T, DocumentError>;

/// Stable content hash of any serialisable value, used for plan freshness and provenance.
pub fn content_hash<T: serde::Serialize>(v: &T) -> String {
    use sha2::{Digest, Sha256};
    let bytes = serde_json::to_vec(v).unwrap_or_default();
    Sha256::digest(&bytes).iter().map(|b| format!("{b:02x}")).collect()
}
