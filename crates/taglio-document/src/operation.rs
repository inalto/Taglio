//! Color-coded operations with one or more process sub-layers.
use crate::{OperationId, PresetId};
use serde::{Deserialize, Serialize};
use taglio_geometry::units::{Degrees, Millis, Mm, MmPerSec, Percent};

/// Taglio's own 30-colour palette: ten hues in three tones.
pub const PALETTE: [[u8; 3]; 30] = [
    [30, 34, 42],
    [214, 48, 49],
    [26, 115, 196],
    [22, 138, 86],
    [214, 122, 18],
    [128, 66, 190],
    [0, 140, 150],
    [200, 44, 130],
    [120, 88, 52],
    [96, 108, 122],
    [70, 76, 92],
    [240, 98, 88],
    [74, 160, 236],
    [70, 184, 124],
    [242, 166, 60],
    [168, 116, 226],
    [44, 184, 192],
    [234, 96, 170],
    [166, 128, 84],
    [140, 152, 166],
    [10, 60, 120],
    [140, 20, 36],
    [12, 84, 60],
    [150, 78, 0],
    [82, 34, 134],
    [0, 92, 104],
    [140, 18, 88],
    [84, 58, 28],
    [104, 130, 20],
    [180, 180, 40],
];

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum ProcessMode {
    Line,
    Fill,
    OffsetFill,
    Image,
}
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct FillSettings {
    /// Distance between scan lines.
    pub interval: Mm,
    pub angle: Degrees,
    pub cross_hatch: bool,
    /// Added to the angle on every further pass.
    pub angle_increment: Degrees,
    /// Extra travel with the beam off on both ends of a line, for constant speed.
    pub overscan: Mm,
    pub bidirectional: bool,
    /// Follow connected areas in a snake pattern instead of crossing gaps on every line.
    pub flood: bool,
    /// Scan along the longest side of each shape.
    pub auto_rotate: bool,
    /// Fill all shapes of the operation together (true) or one by one (false).
    pub group_all: bool,
}
impl Default for FillSettings {
    fn default() -> Self {
        Self {
            interval: Mm(0.1),
            angle: Degrees(0.0),
            cross_hatch: false,
            angle_increment: Degrees(0.0),
            overscan: Mm(2.5),
            bidirectional: true,
            flood: false,
            auto_rotate: false,
            group_all: true,
        }
    }
}
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
pub enum LeadKind {
    #[default]
    Line,
    Arc,
}
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct LeadSettings {
    pub enabled: bool,
    pub kind: LeadKind,
    pub length: Mm,
    /// Angle between the lead and the path tangent.
    pub angle: Degrees,
}
impl Default for LeadSettings {
    fn default() -> Self {
        Self { enabled: false, kind: LeadKind::Line, length: Mm(2.0), angle: Degrees(45.0) }
    }
}
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub enum TabPlacement {
    /// Only positions placed by hand on the shapes.
    Manual,
    Count(u32),
    Spacing(Mm),
}
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct TabSettings {
    pub enabled: bool,
    pub width: Mm,
    pub placement: TabPlacement,
    /// Power inside the tab; zero leaves the material uncut.
    pub power: Percent,
    /// Taglio perforated tab: alternate cut/skip of this length inside the tab.
    pub perforation: Option<Mm>,
}
impl Default for TabSettings {
    fn default() -> Self {
        Self { enabled: false, width: Mm(0.5), placement: TabPlacement::Count(4), power: Percent(0.0), perforation: None }
    }
}
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
pub enum Direction {
    #[default]
    AsDrawn,
    /// Outer contours counter-clockwise, holes clockwise.
    Conventional,
    /// The opposite of `Conventional`.
    Climb,
}
/// Settings only meaningful on devices with the matching capability.
#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct SourceOverrides {
    pub frequency_khz: Option<f64>,
    pub q_pulse_ns: Option<f64>,
    pub laser_on_delay_us: Option<f64>,
    pub laser_off_delay_us: Option<f64>,
    pub mark_end_delay_us: Option<f64>,
    pub polygon_delay_us: Option<f64>,
}
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct ProcessSettings {
    pub mode: ProcessMode,
    pub enabled: bool,
    pub speed: MmPerSec,
    /// Power at zero speed / for the lightest raster shade.
    pub min_power: Percent,
    pub max_power: Percent,
    pub passes: u32,
    pub z_offset: Mm,
    /// Lowered by this much after every pass.
    pub z_step: Mm,
    pub air_assist: bool,
    /// Dwell with the beam on before moving.
    pub pierce: Millis,
    /// Outward offset for outer contours, inward for holes; negative reverses.
    pub kerf: Mm,
    pub overcut: Mm,
    pub direction: Direction,
    pub lead_in: LeadSettings,
    pub lead_out: LeadSettings,
    pub tabs: TabSettings,
    pub fill: FillSettings,
    /// Offset fill: number of rings, `None` fills completely.
    pub max_rings: Option<u32>,
    pub source: SourceOverrides,
}
impl Default for ProcessSettings {
    fn default() -> Self {
        Self {
            mode: ProcessMode::Line,
            enabled: true,
            speed: MmPerSec(20.0),
            min_power: Percent(0.0),
            max_power: Percent(20.0),
            passes: 1,
            z_offset: Mm(0.0),
            z_step: Mm(0.0),
            air_assist: false,
            pierce: Millis(0.0),
            kerf: Mm(0.0),
            overcut: Mm(0.0),
            direction: Direction::AsDrawn,
            lead_in: Default::default(),
            lead_out: Default::default(),
            tabs: Default::default(),
            fill: Default::default(),
            max_rings: None,
            source: Default::default(),
        }
    }
}
impl ProcessSettings {
    pub fn with_mode(mode: ProcessMode) -> Self {
        let speed = if mode == ProcessMode::Line { 20.0 } else { 100.0 };
        Self { mode, speed: MmPerSec(speed), ..Default::default() }
    }
    /// Human-readable problems; empty when valid.
    pub fn problems(&self) -> Vec<String> {
        let mut v = vec![];
        let mut bad = |c: bool, m: &str| {
            if c {
                v.push(m.to_owned())
            }
        };
        let num = |x: f64| x.is_finite();
        bad(!(num(self.speed.0) && self.speed.0 > 0.0), "speed must be greater than zero");
        bad(self.min_power.fraction().is_err(), "minimum power must be 0-100 %");
        bad(self.max_power.fraction().is_err(), "maximum power must be 0-100 %");
        bad(self.min_power.0 > self.max_power.0, "minimum power is above maximum power");
        bad(self.passes == 0 || self.passes > 1000, "passes must be 1-1000");
        bad(!(num(self.fill.interval.0) && self.fill.interval.0 >= 0.005), "line interval must be at least 0.005 mm");
        bad(!(num(self.fill.overscan.0) && self.fill.overscan.0 >= 0.0), "overscan cannot be negative");
        bad(!num(self.kerf.0) || self.kerf.0.abs() > 10.0, "kerf must be within 10 mm");
        bad(!(num(self.overcut.0) && self.overcut.0 >= 0.0), "overcut cannot be negative");
        bad(!(num(self.pierce.0) && self.pierce.0 >= 0.0), "pierce time cannot be negative");
        bad(!num(self.z_offset.0) || !num(self.z_step.0), "Z values must be numbers");
        bad(self.tabs.enabled && !(self.tabs.width.0 > 0.0), "tab width must be greater than zero");
        bad(self.tabs.power.fraction().is_err(), "tab power must be 0-100 %");
        bad(self.tabs.enabled && self.tabs.perforation.is_some_and(|p| !(p.0 > 0.0)), "perforation length must be greater than zero");
        bad(
            self.tabs.enabled && matches!(self.tabs.placement, TabPlacement::Spacing(s) if !(s.0 > self.tabs.width.0)),
            "tab spacing must exceed the tab width",
        );
        bad(self.lead_in.enabled && !(self.lead_in.length.0 > 0.0), "lead-in length must be greater than zero");
        bad(self.lead_out.enabled && !(self.lead_out.length.0 > 0.0), "lead-out length must be greater than zero");
        v
    }
}

/// Link to a material preset together with the settings hash at link time.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct PresetLink {
    pub id: PresetId,
    pub hash: String,
}
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Operation {
    pub id: OperationId,
    pub name: String,
    pub color: [u8; 3],
    pub visible: bool,
    /// Included in jobs.
    pub output: bool,
    /// Higher runs first when priority ordering is enabled.
    pub priority: i32,
    pub preset: Option<PresetLink>,
    /// Executed in order. "Fill and line" is a fill followed by a line sub-layer.
    pub layers: Vec<ProcessSettings>,
}
impl Operation {
    pub fn new(index: usize, mode: ProcessMode) -> Self {
        Self {
            id: OperationId::new(),
            name: format!("Operation {}", index + 1),
            color: PALETTE[index % PALETTE.len()],
            visible: true,
            output: true,
            priority: 0,
            preset: None,
            layers: vec![ProcessSettings::with_mode(mode)],
        }
    }
    pub fn fills(&self) -> bool {
        self.layers.iter().any(|l| l.enabled && matches!(l.mode, ProcessMode::Fill | ProcessMode::OffsetFill))
    }
    pub fn settings_hash(&self) -> String {
        crate::content_hash(&self.layers)
    }
    pub fn preset_is_stale(&self, current_hash: &str) -> bool {
        self.preset.as_ref().is_some_and(|p| p.hash != current_hash)
    }
}
