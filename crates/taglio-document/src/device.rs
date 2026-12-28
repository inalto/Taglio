//! Device profiles: configuration only, never live state.
use crate::DeviceId;
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};

/// What a device can do. The user interface and planner look only at these, never at names.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
pub enum Capability {
    Stream,
    ControllerFiles,
    Home,
    Jog,
    ContinuousJog,
    Frame,
    UserOrigin,
    PositionReport,
    PauseResume,
    AirAssist,
    ZAxis,
    RotaryAxis,
    Feeder,
    Arcs,
    VariablePower,
    GrayscaleRaster,
    Pointer,
    TestFire,
    Settings,
    Firmware,
    Frequency,
    QPulse,
    GalvoTiming,
    Inputs,
    Probe,
}
/// Corner where the machine's zero is. Positive machine axes point into the workspace.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
pub enum OriginCorner {
    #[default]
    BottomLeft,
    BottomRight,
    TopLeft,
    TopRight,
    Center,
}
#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
pub enum Connection {
    /// Design-only.
    #[default]
    Offline,
    Simulator,
    Serial {
        port: String,
        baud: u32,
        dtr: bool,
        flow_control: bool,
    },
    Tcp {
        host: String,
        port: u16,
    },
    Udp {
        host: String,
        port: u16,
        local_port: u16,
    },
    Http {
        url: String,
    },
}
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
pub enum TransferMode {
    /// Keep the controller's receive buffer filled, counting characters.
    #[default]
    Buffered,
    /// Wait for the acknowledgement of each line.
    PingPong,
}
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct MotionLimits {
    pub max_speed_x: f64,
    pub max_speed_y: f64,
    pub acceleration: f64,
    pub rapid_speed: f64,
    pub jog_speed: f64,
    pub frame_speed: f64,
}
impl Default for MotionLimits {
    fn default() -> Self {
        Self { max_speed_x: 200.0, max_speed_y: 200.0, acceleration: 1000.0, rapid_speed: 150.0, jog_speed: 50.0, frame_speed: 50.0 }
    }
}
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct DeviceProfile {
    pub id: DeviceId,
    pub name: String,
    /// Adapter registry key, for example `grbl`.
    pub adapter: String,
    pub width: f64,
    pub height: f64,
    pub origin: OriginCorner,
    pub capabilities: BTreeSet<Capability>,
    pub connection: Connection,
    pub transfer: TransferMode,
    /// Usable controller receive buffer in bytes.
    pub buffer_size: usize,
    pub limits: MotionLimits,
    /// Controller value for 100 % power.
    pub power_scale: f64,
    pub home_on_connect: bool,
    /// Offset of the pointer from the beam.
    pub pointer_offset: (f64, f64),
    /// Adapter-specific options, including the custom G-code profile name.
    pub options: BTreeMap<String, String>,
    pub macros: Vec<Macro>,
    /// Identity of the camera calibration used with this device.
    pub camera: Option<String>,
}
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Macro {
    pub name: String,
    pub body: String,
}
impl Default for DeviceProfile {
    fn default() -> Self {
        Self {
            id: DeviceId::new(),
            name: "Design only".into(),
            adapter: "offline".into(),
            width: 400.0,
            height: 400.0,
            origin: OriginCorner::BottomLeft,
            capabilities: BTreeSet::new(),
            connection: Connection::Offline,
            transfer: TransferMode::Buffered,
            buffer_size: 127,
            limits: Default::default(),
            power_scale: 1000.0,
            home_on_connect: false,
            pointer_offset: (0.0, 0.0),
            options: BTreeMap::new(),
            macros: vec![],
            camera: None,
        }
    }
}
impl DeviceProfile {
    pub fn can(&self, c: Capability) -> bool {
        self.capabilities.contains(&c)
    }
    /// Workspace (bottom-left, Y up) to machine coordinates.
    pub fn to_machine(&self) -> taglio_geometry::Affine {
        use taglio_geometry::Affine;
        let (w, h) = (self.width, self.height);
        match self.origin {
            OriginCorner::BottomLeft => Affine::IDENTITY,
            OriginCorner::BottomRight => Affine::new([-1., 0., 0., 1., w, 0.]),
            OriginCorner::TopLeft => Affine::new([1., 0., 0., -1., 0., h]),
            OriginCorner::TopRight => Affine::new([-1., 0., 0., -1., w, h]),
            OriginCorner::Center => Affine::translate((-w / 2., -h / 2.)),
        }
    }
    /// Machine-space bounds of the usable area.
    pub fn machine_bounds(&self) -> taglio_geometry::Rect {
        let (hw, hh) = (self.width / 2., self.height / 2.);
        match self.origin {
            OriginCorner::Center => taglio_geometry::Rect::new(-hw, -hh, hw, hh),
            _ => taglio_geometry::Rect::new(0., 0., self.width, self.height),
        }
    }
}
