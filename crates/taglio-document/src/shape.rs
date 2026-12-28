use crate::{OperationId, ResourceId, ShapeId};
use serde::{Deserialize, Serialize};
use std::sync::Arc;
use taglio_geometry::{Affine, PathData, Point, Rect};

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Shape {
    pub id: ShapeId,
    #[serde(default)]
    pub name: String,
    /// Operation for leaf shapes; `None` means unassigned (never output, always reported).
    pub operation: Option<OperationId>,
    #[serde(default = "yes")]
    pub visible: bool,
    #[serde(default)]
    pub locked: bool,
    /// Higher is cut first when priority ordering is enabled.
    #[serde(default)]
    pub priority: i32,
    #[serde(default)]
    pub cut_last: bool,
    /// Maps local coordinates to the parent's.
    pub transform: Affine,
    /// Tabs placed by hand.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub tabs: Vec<TabPosition>,
    /// The editable source kept when a shape was converted to a path.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub backup: Option<Box<ShapeKind>>,
    pub kind: ShapeKind,
}
fn yes() -> bool {
    true
}
/// Position along a contour as a fraction of its length.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct TabPosition {
    pub contour: usize,
    pub at: f64,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum ShapeKind {
    Group {
        children: Vec<Arc<Shape>>,
    },
    Array(ArrayShape),
    Path {
        path: Arc<PathData>,
    },
    /// Centred on the local origin.
    Rect {
        width: f64,
        height: f64,
        radius: f64,
    },
    Ellipse {
        rx: f64,
        ry: f64,
    },
    Polygon {
        radius: f64,
        sides: u32,
    },
    Text(TextShape),
    Barcode(BarcodeShape),
    Bitmap(BitmapShape),
    Model(ModelShape),
}
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ArrayShape {
    pub source: Vec<Arc<Shape>>,
    pub layout: ArrayLayout,
    /// Array members left out, by index.
    #[serde(default)]
    pub removed: Vec<u32>,
    /// Added to the variable-text offset for every further member.
    #[serde(default)]
    pub variable_step: i64,
}
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub enum ArrayLayout {
    Grid(GridLayout),
    Circular {
        count: u32,
        /// Relative to the parent.
        center: Point,
        start_deg: f64,
        /// Total angle covered; 360 spreads the copies evenly without repeating the first.
        sweep_deg: f64,
        rotate: bool,
    },
    AlongPath {
        path: PathData,
        count: u32,
        rotate: bool,
    },
}
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct GridLayout {
    pub columns: u32,
    pub rows: u32,
    pub spacing_x: f64,
    pub spacing_y: f64,
    /// Spacing is measured between centres instead of between edges.
    pub center_spacing: bool,
    /// Every odd row / column is shifted by this much.
    pub shift_x: f64,
    pub shift_y: f64,
    pub reverse_x: bool,
    pub reverse_y: bool,
    /// Mirror every other column / row.
    pub mirror_x: bool,
    pub mirror_y: bool,
    /// Maximum random rotation in degrees, reproducible through `seed`.
    pub random_rotation: f64,
    pub seed: u64,
}
impl Default for GridLayout {
    fn default() -> Self {
        Self {
            columns: 2,
            rows: 2,
            spacing_x: 5.0,
            spacing_y: 5.0,
            center_spacing: false,
            shift_x: 0.0,
            shift_y: 0.0,
            reverse_x: false,
            reverse_y: false,
            mirror_x: false,
            mirror_y: false,
            random_rotation: 0.0,
            seed: 1,
        }
    }
}
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
pub enum HAlign {
    #[default]
    Left,
    Center,
    Right,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
pub enum VAlign {
    #[default]
    Baseline,
    Bottom,
    Middle,
    Top,
}
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct TextShape {
    /// May contain variable-text expressions such as `{serial:04}`.
    pub text: String,
    /// Font family, or the file name of an SHX font.
    pub font: String,
    pub bold: bool,
    pub italic: bool,
    /// Capital height in millimetres.
    pub height: f64,
    /// Extra spacing as a percentage of the height.
    pub letter_spacing: f64,
    pub line_spacing: f64,
    pub h_align: HAlign,
    pub v_align: VAlign,
    /// Bend radius: positive bends upwards, zero is straight.
    pub bend_radius: f64,
    /// Baseline path in local coordinates.
    pub on_path: Option<PathData>,
    /// Squeeze the text to this width.
    pub fit_width: Option<f64>,
    pub weld: bool,
    pub upper_case: bool,
    /// Added to serial/CSV counters for this shape.
    pub variable_offset: i64,
}
impl Default for TextShape {
    fn default() -> Self {
        Self {
            text: "Text".into(),
            font: String::new(),
            bold: false,
            italic: false,
            height: 10.0,
            letter_spacing: 0.0,
            line_spacing: 0.0,
            h_align: HAlign::Left,
            v_align: VAlign::Baseline,
            bend_radius: 0.0,
            on_path: None,
            fit_width: None,
            weld: false,
            upper_case: false,
            variable_offset: 0,
        }
    }
}
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum Symbology {
    Qr,
    DataMatrix,
    Aztec,
    Pdf417,
    Code128,
    Code39,
    Code93,
    Ean13,
    Ean8,
    UpcA,
    Itf,
    Codabar,
}
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct BarcodeShape {
    pub symbology: Symbology,
    /// May contain variable-text expressions.
    pub content: String,
    /// Overall size of the symbol without the quiet zone. 2D codes keep square modules inside it.
    pub width: f64,
    pub height: f64,
    /// Quiet zone in modules; only used for the reported bounds and inverted output.
    pub quiet_zone: u32,
    pub human_readable: bool,
    /// Engrave the background instead of the modules.
    pub inverted: bool,
    pub variable_offset: i64,
}
impl Default for BarcodeShape {
    fn default() -> Self {
        Self {
            symbology: Symbology::Qr,
            content: "TAGLIO".into(),
            width: 20.0,
            height: 20.0,
            quiet_zone: 4,
            human_readable: false,
            inverted: false,
            variable_offset: 0,
        }
    }
}
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize, Deserialize)]
pub enum Dither {
    Threshold,
    Ordered,
    Halftone,
    #[default]
    FloydSteinberg,
    Jarvis,
    Stucki,
    Atkinson,
    /// Power follows brightness.
    Grayscale,
    /// Material is removed in slices, one per pass, for depth engraving.
    DepthSlices,
}
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct ImageSettings {
    /// -100..100
    pub brightness: f64,
    /// -100..100
    pub contrast: f64,
    /// 0.1..10, 1 is neutral.
    pub gamma: f64,
    pub invert: bool,
    /// Unsharp mask amount in percent, radius in source pixels and threshold 0..255.
    pub sharpen: f64,
    pub sharpen_radius: f64,
    pub sharpen_threshold: f64,
    pub dither: Dither,
    /// 0..255 for `Threshold`.
    pub threshold: u8,
    pub halftone_lpi: f64,
    pub halftone_angle: f64,
    /// Use the source pixels as they are instead of resampling to the line interval.
    pub pass_through: bool,
}
impl Default for ImageSettings {
    fn default() -> Self {
        Self {
            brightness: 0.0,
            contrast: 0.0,
            gamma: 1.0,
            invert: false,
            sharpen: 0.0,
            sharpen_radius: 1.0,
            sharpen_threshold: 0.0,
            dither: Dither::FloydSteinberg,
            threshold: 128,
            halftone_lpi: 45.0,
            halftone_angle: 45.0,
            pass_through: false,
        }
    }
}
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct BitmapShape {
    pub image: ResourceId,
    /// Size in millimetres of the full source image, centred on the local origin.
    pub width: f64,
    pub height: f64,
    #[serde(default)]
    pub settings: ImageSettings,
    /// Only the inside of these closed paths (local coordinates) is output.
    #[serde(default)]
    pub mask: Option<PathData>,
    /// Crop rectangle in local coordinates.
    #[serde(default)]
    pub crop: Option<Rect>,
}
/// A relief: an STL mesh or height-map image engraved with depth-dependent power or slices.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ModelShape {
    pub source: ResourceId,
    pub width: f64,
    pub height: f64,
    pub settings: ImageSettings,
    /// Rotation of a mesh before projection along Z, in degrees.
    #[serde(default)]
    pub rotation: [f64; 3],
    #[serde(default)]
    pub show_wireframe: bool,
}

impl Shape {
    pub fn new(kind: ShapeKind, operation: Option<OperationId>) -> Self {
        Self {
            id: ShapeId::new(),
            name: String::new(),
            operation,
            visible: true,
            locked: false,
            priority: 0,
            cut_last: false,
            transform: Affine::IDENTITY,
            tabs: vec![],
            backup: None,
            kind,
        }
    }
    pub fn path(p: PathData, operation: Option<OperationId>) -> Self {
        Self::new(ShapeKind::Path { path: Arc::new(p) }, operation)
    }
    pub fn at(mut self, x: f64, y: f64) -> Self {
        self.transform = Affine::translate((x, y)) * self.transform;
        self
    }
    pub fn kind_name(&self) -> &'static str {
        match self.kind {
            ShapeKind::Group { .. } => "Group",
            ShapeKind::Array(_) => "Array",
            ShapeKind::Path { .. } => "Path",
            ShapeKind::Rect { .. } => "Rectangle",
            ShapeKind::Ellipse { .. } => "Ellipse",
            ShapeKind::Polygon { .. } => "Polygon",
            ShapeKind::Text(_) => "Text",
            ShapeKind::Barcode(_) => "Barcode",
            ShapeKind::Bitmap(_) => "Image",
            ShapeKind::Model(_) => "Relief",
        }
    }
    pub fn label(&self) -> &str {
        if self.name.is_empty() { self.kind_name() } else { &self.name }
    }
    pub fn children(&self) -> &[Arc<Shape>] {
        match &self.kind {
            ShapeKind::Group { children } => children,
            ShapeKind::Array(a) => &a.source,
            _ => &[],
        }
    }
    pub fn children_mut(&mut self) -> Option<&mut Vec<Arc<Shape>>> {
        match &mut self.kind {
            ShapeKind::Group { children } => Some(children),
            ShapeKind::Array(a) => Some(&mut a.source),
            _ => None,
        }
    }
    pub fn is_container(&self) -> bool {
        matches!(self.kind, ShapeKind::Group { .. } | ShapeKind::Array(_))
    }
    pub fn is_raster(&self) -> bool {
        matches!(self.kind, ShapeKind::Bitmap(_) | ShapeKind::Model(_))
    }
    /// Deep copy with fresh identifiers.
    pub fn duplicate(&self) -> Self {
        let mut s = self.clone();
        s.id = ShapeId::new();
        if let Some(c) = s.children_mut() {
            c.iter_mut().for_each(|c| *c = Arc::new(c.duplicate()));
        }
        s
    }
    /// Visit this shape and all descendants.
    pub fn walk<'a>(&'a self, f: &mut dyn FnMut(&'a Shape)) {
        f(self);
        self.children().iter().for_each(|c| c.walk(f));
    }
    pub fn set_operation(&mut self, op: Option<OperationId>) {
        if let Some(c) = self.children_mut() {
            c.iter_mut().for_each(|c| Arc::make_mut(c).set_operation(op));
        } else {
            self.operation = op;
        }
    }
}
