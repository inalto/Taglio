//! Geometry kernel. All lengths are millimetres, +X right, +Y up, angles counter-clockwise.
//! This crate knows nothing about documents, devices or user interface.
pub mod boolean;
pub mod edit;
pub mod hygiene;
pub mod nest;
pub mod path;
pub mod units;
pub mod warp;

pub use kurbo::{Affine, Point, Rect, Vec2};
pub use path::{Contour, Node, NodeId, PathData, Polyline, Segment};

/// Default flattening tolerance in millimetres.
pub const DEFAULT_TOLERANCE: f64 = 0.01;

#[derive(Debug, thiserror::Error, Clone, PartialEq)]
pub enum GeometryError {
    #[error("this operation needs closed paths; {0} open path(s) found. Close them first")]
    OpenPath(usize),
    #[error("the path intersects itself; simplify or weld it first")]
    SelfIntersecting,
    #[error("the operation produced no geometry (the distance may be too large)")]
    Empty,
    #[error("invalid value: {0}")]
    Invalid(String),
    #[error("node not found")]
    NoSuchNode,
    #[error("no intersection found")]
    NoIntersection,
    #[error("cancelled")]
    Cancelled,
}
pub type Result<T> = std::result::Result<T, GeometryError>;

/// Axis-aligned bounds that can be empty.
pub fn union_bounds(it: impl IntoIterator<Item = Option<Rect>>) -> Option<Rect> {
    it.into_iter().flatten().reduce(|a, b| a.union(b))
}
