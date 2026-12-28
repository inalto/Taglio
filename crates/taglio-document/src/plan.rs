//! Planned toolpaths: the immutable result of planning, shared by preview and encoders.
use crate::{DeviceId, OperationId, ShapeId, SourceOverrides};
use serde::{Deserialize, Serialize};
use taglio_geometry::{Affine, Point, Rect};

/// Power in hundredths of a percent (0..=10000).
pub type Power = u16;
pub const FULL_POWER: Power = 10_000;

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub enum MoveKind {
    /// Beam off.
    Rapid,
    /// Beam off at process speed: overscan and tabs.
    Coast,
    /// Beam at constant power. A bulge other than zero makes it a circular arc.
    Cut { power: Power, bulge: f64 },
    /// Evenly spaced cells between start and end, each with its own power.
    Raster { powers: Vec<Power> },
    /// Stand still, optionally with the beam on.
    Dwell { power: Power, millis: f64 },
}
/// Machine-space move. The start is the end of the previous move.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Move {
    pub kind: MoveKind,
    pub to: Point,
    /// Index into [`ToolpathPlan::blocks`].
    pub block: u32,
    pub shape: Option<ShapeId>,
}
/// Process settings shared by a run of consecutive moves.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Block {
    pub operation: OperationId,
    pub operation_name: String,
    pub color: [u8; 3],
    pub layer: usize,
    pub pass: u32,
    /// Millimetres per second.
    pub speed: f64,
    pub z: f64,
    pub air_assist: bool,
    /// Scale power with speed where the controller can.
    pub variable_power: bool,
    pub source: SourceOverrides,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
pub enum Severity {
    Info,
    Warning,
    /// Output is refused.
    Error,
}
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Diagnostic {
    pub severity: Severity,
    /// Stable machine-readable code such as `out_of_bounds`.
    pub code: String,
    pub message: String,
    /// What the user can do about it.
    pub remedy: String,
    pub shape: Option<ShapeId>,
    pub operation: Option<OperationId>,
}
#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
pub struct PlanStats {
    pub rapid_mm: f64,
    pub cut_mm: f64,
    pub engrave_mm: f64,
    /// Estimates from the declared motion model, never measured times.
    pub rapid_s: f64,
    pub cut_s: f64,
    pub engrave_s: f64,
    pub dwell_s: f64,
}
impl PlanStats {
    pub fn total_s(&self) -> f64 {
        self.rapid_s + self.cut_s + self.engrave_s + self.dwell_s
    }
}
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ToolpathPlan {
    /// Machine position where the plan starts (beam off).
    pub start: Point,
    pub moves: Vec<Move>,
    pub blocks: Vec<Block>,
    pub diagnostics: Vec<Diagnostic>,
    pub stats: PlanStats,
    /// Estimated end time of every move in seconds.
    pub times: Vec<f64>,
    /// Bounds of beam-on moves in machine space.
    pub bounds: Option<Rect>,
    /// Bounds including overscan and leads.
    pub travel_bounds: Option<Rect>,
    /// Design to machine transform that was applied.
    pub placement: Affine,
    /// True if coordinates are relative to the job origin rather than machine zero.
    pub relative: bool,
    /// Hash of the project the plan was made from.
    pub project_hash: String,
    pub device: Option<DeviceId>,
    pub device_hash: String,
    /// Hash over moves and blocks.
    pub plan_hash: String,
}
impl ToolpathPlan {
    pub fn has_errors(&self) -> bool {
        self.diagnostics.iter().any(|d| d.severity == Severity::Error)
    }
    pub fn compute_hash(&self) -> String {
        crate::content_hash(&(&self.moves, &self.blocks, self.start, self.relative))
    }
    /// Start point of move `i`.
    pub fn from(&self, i: usize) -> Point {
        if i == 0 { self.start } else { self.moves[i - 1].to }
    }
}
/// Encoded output for one device. Immutable once created.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ControllerJob {
    pub adapter: String,
    pub file_extension: String,
    pub payload: Vec<u8>,
    pub sha256: String,
    pub plan_hash: String,
    pub device_hash: String,
    pub profile_snapshot: String,
    pub notes: Vec<String>,
}
