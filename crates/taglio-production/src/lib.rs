//! Production tools: rotary axes, test patterns, galvo correction, repeat marking with a part
//! feeder, centre finding, parametric shapes and game-controller jogging.
//!
//! Everything here is pure computation. The only thing that "moves" is
//! [`feeder::SimulatedFeeder`], which is labelled SIMULATOR.
// `!(x > 0.0)` is written on purpose: unlike `x <= 0.0` it also refuses NaN.
#![allow(clippy::neg_cmp_op_on_partial_ord)]
pub mod batch;
pub mod center;
pub mod feeder;
pub mod galvo;
pub mod generators;
pub mod jog;
pub mod rotary;
pub mod shapes;

pub use batch::{Action, BatchRunner, BatchState, Decision, Event, Station};
pub use feeder::{Feeder, FeederError, FeederLimits, SimulatedFeeder};
pub use galvo::{CorrectionKind, GalvoCorrection};
pub use generators::Range;
pub use jog::{JogIntent, JogMapping, PadState};
pub use rotary::{RotarySlice, RotaryView};

#[derive(Debug, Clone, PartialEq, thiserror::Error)]
pub enum ProductionError {
    #[error("invalid value: {0}")]
    Invalid(String),
    #[error("not supported: {0}")]
    Unsupported(String),
    #[error("{0}")]
    Rejected(String),
    #[error("this file cannot be used: {0}")]
    BadFile(String),
    #[error(transparent)]
    Geometry(#[from] taglio_geometry::GeometryError),
}
pub type Result<T> = std::result::Result<T, ProductionError>;

fn invalid<T>(m: impl Into<String>) -> Result<T> {
    Err(ProductionError::Invalid(m.into()))
}
/// Parse JSON that carries `version: 1`.
fn from_json<T: serde::de::DeserializeOwned>(text: &str) -> Result<T> {
    let bad = |m: String| ProductionError::BadFile(m);
    let v: serde_json::Value = serde_json::from_str(text).map_err(|e| bad(e.to_string()))?;
    match v.get("version").and_then(|v| v.as_u64()) {
        Some(1) => serde_json::from_value(v).map_err(|e| bad(e.to_string())),
        Some(n) => Err(bad(format!("format version {n} needs a newer Taglio"))),
        None => Err(bad("the version is missing".into())),
    }
}
fn to_json<T: serde::Serialize>(v: &T) -> Result<String> {
    serde_json::to_string_pretty(v).map_err(|e| ProductionError::BadFile(e.to_string()))
}
