use crate::*;
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::sync::Arc;
use taglio_geometry::units::{LengthUnit, SpeedUnit};
use taglio_geometry::{Point, Rect};

pub const SCHEMA_VERSION: u32 = 1;

/// Binary data (image or mesh) shared between shapes. The bytes are stored beside the JSON.
#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
pub struct Resource {
    pub name: String,
    /// Where the file came from, used by "refresh" and "relink".
    #[serde(default)]
    pub source_path: Option<String>,
    #[serde(default)]
    pub sha256: String,
    /// Original encoded file. Empty when the resource is missing.
    #[serde(skip)]
    pub bytes: Arc<Vec<u8>>,
}
impl Resource {
    pub fn new(name: impl Into<String>, source_path: Option<String>, bytes: Vec<u8>) -> Self {
        use sha2::{Digest, Sha256};
        let sha256 = Sha256::digest(&bytes).iter().map(|b| format!("{b:02x}")).collect();
        Self { name: name.into(), source_path, sha256, bytes: Arc::new(bytes) }
    }
    pub fn is_missing(&self) -> bool {
        self.bytes.is_empty()
    }
}
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
pub enum StartMode {
    /// Design coordinates are machine coordinates.
    #[default]
    Absolute,
    /// The job origin is placed at the current laser position.
    CurrentPosition,
    /// The job origin is placed at the origin stored in the machine.
    UserOrigin,
}
/// Nine reference points, column and row 0..=2 from the bottom-left.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Anchor {
    pub col: u8,
    pub row: u8,
}
impl Anchor {
    pub const CENTER: Self = Self { col: 1, row: 1 };
    pub fn of(self, r: Rect) -> Point {
        Point::new(r.x0 + r.width() * self.col.min(2) as f64 / 2.0, r.y0 + r.height() * self.row.min(2) as f64 / 2.0)
    }
}
#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct JobSettings {
    pub start: StartMode,
    pub origin: Anchor,
    pub selection_only: bool,
    /// Compute the job origin from the selection instead of the whole design.
    pub selection_origin: bool,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum OrderRule {
    Operation,
    Group,
    Priority,
}
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct OptimizationSettings {
    /// Applied in this sequence, most significant first.
    pub order: Vec<OrderRule>,
    pub inner_first: bool,
    pub reduce_travel: bool,
    pub choose_start: bool,
    pub choose_direction: bool,
    /// Prefer candidates that keep heat apart / directions steady (score based ordering).
    pub score_heat: f64,
    pub remove_overlaps: bool,
    pub overlap_tolerance: f64,
    pub curve_tolerance: f64,
    /// Keep arcs in the output if the device supports them.
    pub keep_arcs: bool,
}
impl Default for OptimizationSettings {
    fn default() -> Self {
        Self {
            order: vec![OrderRule::Operation],
            inner_first: true,
            reduce_travel: true,
            choose_start: false,
            choose_direction: false,
            score_heat: 0.0,
            remove_overlaps: false,
            overlap_tolerance: 0.02,
            curve_tolerance: 0.02,
            keep_arcs: true,
        }
    }
}
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Grid {
    pub spacing: f64,
    pub visible: bool,
    pub snap_grid: bool,
    pub snap_objects: bool,
    pub snap_guides: bool,
}
impl Default for Grid {
    fn default() -> Self {
        Self { spacing: 10.0, visible: true, snap_grid: true, snap_objects: true, snap_guides: true }
    }
}
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct Guide {
    pub vertical: bool,
    pub pos: f64,
}
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ChecklistItem {
    pub text: String,
    pub required: bool,
}
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct VariableSources {
    pub start: i64,
    pub current: i64,
    pub end: Option<i64>,
    pub increment: i64,
    /// Advance `current` after a job has completed successfully.
    pub auto_advance: bool,
    pub csv: Option<CsvTable>,
}
impl Default for VariableSources {
    fn default() -> Self {
        Self { start: 1, current: 1, end: None, increment: 1, auto_advance: false, csv: None }
    }
}
#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
pub struct CsvTable {
    pub name: String,
    pub header: Vec<String>,
    pub rows: Vec<Vec<String>>,
}
#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct PrintAndCut {
    pub enabled: bool,
    pub design_targets: [Option<Point>; 2],
    pub machine_targets: [Option<Point>; 2],
    pub allow_scaling: bool,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
pub enum RotaryKind {
    #[default]
    Chuck,
    Roller,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
pub enum Axis {
    X,
    #[default]
    Y,
    Z,
    A,
}
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct RotarySettings {
    pub enabled: bool,
    pub kind: RotaryKind,
    /// Machine axis that drives the rotary.
    pub axis: Axis,
    pub object_diameter: f64,
    pub roller_diameter: f64,
    /// Motor distance in millimetres (or degrees) the controller needs for one full turn of the
    /// chuck or roller.
    pub units_per_turn: f64,
    pub mirror: bool,
    /// Second diameter for tapered objects.
    pub taper_diameter: Option<f64>,
    /// Compensate the beam angle on the cylinder (galvo heads).
    pub cylinder_correction: bool,
    /// Distance from the scan head to the top of the object, for `cylinder_correction`.
    pub lens_height: Option<f64>,
    /// Rotate in slices of this many millimetres instead of continuously.
    pub slice: Option<f64>,
}
impl Default for RotarySettings {
    fn default() -> Self {
        Self {
            enabled: false,
            kind: RotaryKind::Chuck,
            axis: Axis::Y,
            object_diameter: 50.0,
            roller_diameter: 50.0,
            units_per_turn: 100.0,
            mirror: false,
            taper_diameter: None,
            cylinder_correction: false,
            lens_height: None,
            slice: None,
        }
    }
}
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct FeederSettings {
    pub enabled: bool,
    pub axis: Axis,
    pub distance: f64,
    pub speed: f64,
    pub repeats: u32,
    pub settle_ms: f64,
}
impl Default for FeederSettings {
    fn default() -> Self {
        Self { enabled: false, axis: Axis::A, distance: 50.0, speed: 20.0, repeats: 1, settle_ms: 200.0 }
    }
}
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
pub enum Trigger {
    #[default]
    Immediate,
    /// Wait for the operator before every item.
    Operator,
    /// Wait for a numbered controller input.
    Input(u8),
}
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct RepeatSettings {
    pub enabled: bool,
    pub count: u32,
    pub counter: u32,
    pub stop_at: Option<u32>,
    pub trigger: Trigger,
}
impl Default for RepeatSettings {
    fn default() -> Self {
        Self { enabled: false, count: 1, counter: 0, stop_at: None, trigger: Trigger::Immediate }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Project {
    pub schema: u32,
    pub id: ProjectId,
    #[serde(default)]
    pub name: String,
    /// Workspace width and height.
    pub workspace: (f64, f64),
    #[serde(default)]
    pub units: LengthUnit,
    #[serde(default)]
    pub speed_units: SpeedUnit,
    #[serde(default)]
    pub grid: Grid,
    #[serde(default)]
    pub guides: Vec<Guide>,
    /// Draw order, bottom first.
    pub shapes: Vec<Arc<Shape>>,
    pub operations: Vec<Operation>,
    #[serde(default)]
    pub device: Option<DeviceId>,
    #[serde(default)]
    pub job: JobSettings,
    #[serde(default)]
    pub optimization: OptimizationSettings,
    #[serde(default)]
    pub material_height: f64,
    #[serde(default)]
    pub print_and_cut: PrintAndCut,
    #[serde(default)]
    pub rotary: RotarySettings,
    #[serde(default)]
    pub feeder: FeederSettings,
    #[serde(default)]
    pub repeat: RepeatSettings,
    #[serde(default)]
    pub variables: VariableSources,
    #[serde(default)]
    pub notes: String,
    #[serde(default)]
    pub show_notes_on_open: bool,
    #[serde(default)]
    pub checklist: Vec<ChecklistItem>,
    #[serde(default)]
    pub resources: BTreeMap<ResourceId, Resource>,
}
impl Default for Project {
    fn default() -> Self {
        Self::new(400.0, 400.0)
    }
}
impl Project {
    pub fn new(width: f64, height: f64) -> Self {
        Self {
            schema: SCHEMA_VERSION,
            id: ProjectId::new(),
            name: String::new(),
            workspace: (width, height),
            units: Default::default(),
            speed_units: Default::default(),
            grid: Default::default(),
            guides: vec![],
            shapes: vec![],
            operations: vec![Operation::new(0, ProcessMode::Line)],
            device: None,
            job: Default::default(),
            optimization: Default::default(),
            material_height: 0.0,
            print_and_cut: Default::default(),
            rotary: Default::default(),
            feeder: Default::default(),
            repeat: Default::default(),
            variables: Default::default(),
            notes: String::new(),
            show_notes_on_open: false,
            checklist: vec![],
            resources: Default::default(),
        }
    }
    pub fn workspace_rect(&self) -> Rect {
        Rect::new(0.0, 0.0, self.workspace.0, self.workspace.1)
    }
    pub fn operation(&self, id: OperationId) -> Option<&Operation> {
        self.operations.iter().find(|o| o.id == id)
    }
    pub fn operation_mut(&mut self, id: OperationId) -> Result<&mut Operation> {
        self.operations.iter_mut().find(|o| o.id == id).ok_or(DocumentError::NoSuchOperation)
    }
    /// Operation with this palette colour, created on demand.
    pub fn operation_for_color(&mut self, color: [u8; 3], mode: ProcessMode) -> OperationId {
        if let Some(o) = self.operations.iter().find(|o| o.color == color) {
            return o.id;
        }
        let mut o = Operation::new(self.operations.len(), mode);
        o.color = color;
        self.operations.push(o);
        self.operations[self.operations.len() - 1].id
    }
    pub fn find(&self, id: ShapeId) -> Option<&Shape> {
        fn go(v: &[Arc<Shape>], id: ShapeId) -> Option<&Shape> {
            v.iter().find_map(|s| if s.id == id { Some(&**s) } else { go(s.children(), id) })
        }
        go(&self.shapes, id)
    }
    pub fn find_mut(&mut self, id: ShapeId) -> Result<&mut Shape> {
        fn has(s: &Shape, id: ShapeId) -> bool {
            s.id == id || s.children().iter().any(|c| has(c, id))
        }
        fn go(v: &mut [Arc<Shape>], id: ShapeId) -> Option<&mut Shape> {
            // Only clone along the path that leads to the shape.
            let i = v.iter().position(|s| has(s, id))?;
            let s = Arc::make_mut(&mut v[i]);
            if s.id == id { Some(s) } else { go(s.children_mut()?, id) }
        }
        go(&mut self.shapes, id).ok_or(DocumentError::NoSuchShape)
    }
    pub fn add_resource(&mut self, r: Resource) -> ResourceId {
        if let Some((id, _)) = self.resources.iter().find(|(_, x)| x.sha256 == r.sha256 && !x.is_missing()) {
            return *id;
        }
        let id = ResourceId::new();
        self.resources.insert(id, r);
        id
    }
    pub fn used_resources(&self) -> std::collections::BTreeSet<ResourceId> {
        // Conversion backups count too: restoring one needs its picture.
        fn collect(k: &ShapeKind, out: &mut std::collections::BTreeSet<ResourceId>) {
            let children = match k {
                ShapeKind::Bitmap(b) => {
                    out.insert(b.image);
                    return;
                }
                ShapeKind::Model(m) => {
                    out.insert(m.source);
                    return;
                }
                ShapeKind::Group { children } => children,
                ShapeKind::Array(a) => &a.source,
                _ => return,
            };
            children.iter().for_each(|c| shape(c, out));
        }
        fn shape(s: &Shape, out: &mut std::collections::BTreeSet<ResourceId>) {
            collect(&s.kind, out);
            if let Some(b) = &s.backup {
                collect(b, out);
            }
        }
        let mut out = std::collections::BTreeSet::new();
        self.shapes.iter().for_each(|s| shape(s, &mut out));
        out
    }
    pub fn missing_resources(&self) -> Vec<(ResourceId, &Resource)> {
        let used = self.used_resources();
        self.resources.iter().filter(|(k, r)| used.contains(k) && r.is_missing()).map(|(k, r)| (*k, r)).collect()
    }
    /// Hash over everything that can influence a plan.
    pub fn plan_hash(&self) -> String {
        content_hash(&(
            &self.shapes,
            &self.operations,
            &self.job,
            &self.optimization,
            &self.rotary,
            &self.print_and_cut,
            &self.variables,
            &self.resources,
            self.workspace,
            self.material_height,
        ))
    }
}
