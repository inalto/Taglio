//! Which devices exist, what they can do and how far that has been tested.
use crate::clock::{Clock, SystemClock};
use crate::fake::FakeAdapter;
use crate::gcode::{self, EncodeError, EncodeOptions, GcodeProfile, ProfileError, ProfileSet};
use crate::session::{Dialect, Event, Session, SessionError, SessionOptions};
use crate::sim::{FaultPlan, SimConfig, SimDialect, Simulator};
use crate::transport::{self, PortInfo, Serial, Transport, TransportError};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;
use std::sync::mpsc::Receiver;
use std::time::Duration;
use taglio_document::device::*;
use taglio_document::plan::{ControllerJob, ToolpathPlan};

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize)]
pub enum OperationKind {
    /// Output of vector jobs.
    Encode,
    Raster,
    Arcs,
    Stream,
    ControllerFiles,
    Home,
    Jog,
    Frame,
    UserOrigin,
    PauseResume,
    TestFire,
    Pointer,
    Settings,
    Firmware,
}
impl OperationKind {
    pub const ALL: [OperationKind; 14] = {
        use OperationKind::*;
        [Encode, Raster, Arcs, Stream, ControllerFiles, Home, Jog, Frame, UserOrigin, PauseResume, TestFire, Pointer, Settings, Firmware]
    };
}
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub enum SupportLevel {
    Unsupported(String),
    /// Written from public documentation, not exercised by a test.
    Experimental,
    /// Exercised against this crate's simulator only.
    SimulatorTested,
    /// Confirmed on a real machine. No adapter has this level yet.
    HardwareVerified,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
pub enum TransportKind {
    Serial,
    Tcp,
    Udp,
    Http,
    Simulator,
    File,
}
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct DeviceDescriptor {
    pub id: String,
    pub name: String,
    /// Defaults for a new profile.
    pub capabilities: BTreeSet<Capability>,
    pub transports: Vec<TransportKind>,
    pub support: BTreeMap<OperationKind, SupportLevel>,
    pub notes: String,
}
impl DeviceDescriptor {
    pub fn is_supported(&self) -> bool {
        self.support.values().any(|s| !matches!(s, SupportLevel::Unsupported(_)))
    }
}
#[derive(Debug, Clone, PartialEq, thiserror::Error)]
pub enum AdapterError {
    #[error("there is no adapter '{0}'")]
    Unknown(String),
    #[error("{device} is not supported: {reason}")]
    Unsupported { device: String, reason: String },
    #[error("{device} cannot be reached over this connection; choose one of: {possible}")]
    Connection { device: String, possible: String },
    #[error("the device profile is not valid: {0}")]
    Profile(String),
    #[error(transparent)]
    Encode(#[from] EncodeError),
    #[error(transparent)]
    Gcode(#[from] ProfileError),
    #[error(transparent)]
    Session(#[from] SessionError),
    #[error(transparent)]
    Transport(#[from] TransportError),
}
pub trait Adapter: Send + Sync {
    fn descriptor(&self) -> &DeviceDescriptor;
    /// Resolved G-code profile for a device: its option `gcode_profile`, or the adapter's default.
    fn gcode_profile(&self, device: &DeviceProfile, profiles: &ProfileSet) -> Result<GcodeProfile, AdapterError>;
    fn encode(
        &self,
        plan: &ToolpathPlan,
        device: &DeviceProfile,
        profiles: &ProfileSet,
        options: &EncodeOptions,
    ) -> Result<ControllerJob, AdapterError>;
    /// Prepares a session. Nothing is opened before `Session::connect`.
    fn session(
        &self,
        device: &DeviceProfile,
        profiles: &ProfileSet,
        options: SessionOptions,
        clock: Arc<dyn Clock>,
    ) -> Result<(Session, Receiver<Event>), AdapterError>;
    /// Safe starting values. The connection stays offline until the user configures it.
    fn new_profile(&self) -> Result<DeviceProfile, AdapterError> {
        let d = self.descriptor();
        if let Some(e) = blocker(d) {
            return Err(e);
        }
        Ok(DeviceProfile { name: d.name.clone(), adapter: d.id.clone(), capabilities: d.capabilities.clone(), ..Default::default() })
    }
}
/// Device option that names the G-code profile.
pub const PROFILE_OPTION: &str = "gcode_profile";

fn blocker(d: &DeviceDescriptor) -> Option<AdapterError> {
    if d.is_supported() {
        return None;
    }
    let reason =
        d.support.values().find_map(|s| if let SupportLevel::Unsupported(r) = s { Some(r.clone()) } else { None }).unwrap_or_default();
    Some(AdapterError::Unsupported { device: d.name.clone(), reason })
}
struct Gcode {
    d: DeviceDescriptor,
    profile: &'static str,
    /// `None` for adapters that only write files.
    dialect: Option<(Dialect, SimDialect)>,
    defaults: fn(&mut DeviceProfile),
}
impl Adapter for Gcode {
    fn descriptor(&self) -> &DeviceDescriptor {
        &self.d
    }
    fn gcode_profile(&self, device: &DeviceProfile, profiles: &ProfileSet) -> Result<GcodeProfile, AdapterError> {
        Ok(profiles.resolve(device.options.get(PROFILE_OPTION).map_or(self.profile, |s| s))?)
    }
    fn encode(
        &self,
        plan: &ToolpathPlan,
        device: &DeviceProfile,
        profiles: &ProfileSet,
        options: &EncodeOptions,
    ) -> Result<ControllerJob, AdapterError> {
        Ok(gcode::encode_with(plan, device, &self.gcode_profile(device, profiles)?, options, &mut |_| true)?)
    }
    fn session(
        &self,
        device: &DeviceProfile,
        profiles: &ProfileSet,
        options: SessionOptions,
        clock: Arc<dyn Clock>,
    ) -> Result<(Session, Receiver<Event>), AdapterError> {
        let Some((dialect, sim)) = self.dialect else {
            return Err(AdapterError::Unsupported {
                device: self.d.name.clone(),
                reason: "it only writes files; export the job and run it on the machine".into(),
            });
        };
        let kind = match device.connection {
            Connection::Offline => None,
            Connection::Simulator => Some(TransportKind::Simulator),
            Connection::Serial { .. } => Some(TransportKind::Serial),
            Connection::Tcp { .. } => Some(TransportKind::Tcp),
            Connection::Udp { .. } => Some(TransportKind::Udp),
            Connection::Http { .. } => Some(TransportKind::Http),
        };
        if !kind.is_some_and(|k| self.d.transports.contains(&k)) {
            let possible = self.d.transports.iter().map(|t| format!("{t:?}")).collect::<Vec<_>>().join(", ");
            return Err(AdapterError::Connection { device: self.d.name.clone(), possible });
        }
        let t: Box<dyn Transport> = match device.connection {
            Connection::Simulator => Box::new(Simulator::new_real_time(SimConfig::for_device(device, sim), FaultPlan::default())),
            ref c => transport::from_connection(c)?,
        };
        Ok(Session::spawn(t, device.clone(), self.gcode_profile(device, profiles)?, SessionOptions { dialect, ..options }, clock)?)
    }
    fn new_profile(&self) -> Result<DeviceProfile, AdapterError> {
        let mut p = DeviceProfile {
            name: self.d.name.clone(),
            adapter: self.d.id.clone(),
            capabilities: self.d.capabilities.clone(),
            ..Default::default()
        };
        p.options.insert(PROFILE_OPTION.into(), self.profile.into());
        (self.defaults)(&mut p);
        Ok(p)
    }
}
struct Unavailable(DeviceDescriptor);
impl Unavailable {
    fn refuse<T>(&self) -> Result<T, AdapterError> {
        Err(blocker(&self.0).unwrap_or_else(|| AdapterError::Unknown(self.0.id.clone())))
    }
}
impl Adapter for Unavailable {
    fn descriptor(&self) -> &DeviceDescriptor {
        &self.0
    }
    fn gcode_profile(&self, _: &DeviceProfile, _: &ProfileSet) -> Result<GcodeProfile, AdapterError> {
        self.refuse()
    }
    fn encode(&self, _: &ToolpathPlan, _: &DeviceProfile, _: &ProfileSet, _: &EncodeOptions) -> Result<ControllerJob, AdapterError> {
        self.refuse()
    }
    fn session(
        &self,
        _: &DeviceProfile,
        _: &ProfileSet,
        _: SessionOptions,
        _: Arc<dyn Clock>,
    ) -> Result<(Session, Receiver<Event>), AdapterError> {
        self.refuse()
    }
    fn new_profile(&self) -> Result<DeviceProfile, AdapterError> {
        if self.0.id == "offline" { Ok(DeviceProfile::default()) } else { self.refuse() }
    }
}
fn unavailable(id: &str, name: &str, reason: &str) -> Box<dyn Adapter> {
    let support = OperationKind::ALL.iter().map(|k| (*k, SupportLevel::Unsupported(reason.into()))).collect();
    Box::new(Unavailable(DeviceDescriptor {
        id: id.into(),
        name: name.into(),
        capabilities: BTreeSet::new(),
        transports: vec![],
        support,
        notes: reason.into(),
    }))
}
const NOT_DONE: &str = "not implemented for this device";
fn levels(tested: &[OperationKind], experimental: &[OperationKind]) -> BTreeMap<OperationKind, SupportLevel> {
    let level = |k: &OperationKind| {
        if tested.contains(k) {
            SupportLevel::SimulatorTested
        } else if experimental.contains(k) {
            SupportLevel::Experimental
        } else {
            SupportLevel::Unsupported(NOT_DONE.into())
        }
    };
    OperationKind::ALL.iter().map(|k| (*k, level(k))).collect()
}

/// Every adapter, supported or not, in display order.
pub fn registry() -> Vec<Box<dyn Adapter>> {
    use Capability as C;
    use OperationKind::*;
    use TransportKind as T;
    let base: BTreeSet<C> = [
        C::Stream,
        C::Home,
        C::Jog,
        C::ContinuousJog,
        C::Frame,
        C::UserOrigin,
        C::PositionReport,
        C::PauseResume,
        C::AirAssist,
        C::Arcs,
        C::GrayscaleRaster,
        C::TestFire,
    ]
    .into();
    let with = |extra: &[C]| base.iter().chain(extra).copied().collect::<BTreeSet<_>>();
    let grbl = Some((Dialect::Grbl, SimDialect::Grbl));
    let all = [Encode, Raster, Arcs, Stream, Home, Jog, Frame, UserOrigin, PauseResume, TestFire, Pointer, Settings];
    let make = |id: &str,
                name: &str,
                capabilities,
                transports: &[T],
                support,
                notes: &str,
                profile,
                dialect,
                defaults: fn(&mut DeviceProfile)|
     -> Box<dyn Adapter> {
        Box::new(Gcode {
            d: DeviceDescriptor {
                id: id.into(),
                name: name.into(),
                capabilities,
                transports: transports.into(),
                support,
                notes: notes.into(),
            },
            profile,
            dialect,
            defaults,
        })
    };
    let none: fn(&mut DeviceProfile) = |_| {};
    let net = [T::Serial, T::Tcp, T::Simulator];
    let mut v = vec![
        make(
            "grbl",
            "GRBL 1.1",
            with(&[C::VariablePower, C::Settings]),
            &net,
            levels(&all, &[]),
            "Needs laser mode ($32=1). Power follows the speed (M4) where the operation asks for it.",
            gcode::GRBL_DYNAMIC,
            grbl,
            none,
        ),
        make(
            "grbl-m3",
            "GRBL 1.1, constant power",
            with(&[C::Settings]),
            &net,
            levels(&all, &[]),
            "Needs laser mode ($32=1). Uses M3 only.",
            gcode::GRBL_CONSTANT,
            grbl,
            none,
        ),
        make(
            "fluidnc",
            "FluidNC / grblHAL",
            with(&[C::VariablePower]),
            &net,
            levels(&[], &[Encode, Raster, Arcs, Stream, Home, Jog, Frame, UserOrigin, PauseResume, TestFire, Pointer]),
            "Uses the GRBL 1.1 command set that both projects document. Their extensions, settings and file systems are not used.",
            gcode::GRBL_DYNAMIC,
            grbl,
            none,
        ),
        make(
            "marlin",
            "Marlin 2.x",
            with(&[C::VariablePower, C::ControllerFiles]),
            &net,
            levels(&[Encode, Raster, Arcs, Stream, ControllerFiles, Home, Jog, Frame, UserOrigin, PauseResume, TestFire], &[Pointer]),
            "Needs LASER_FEATURE with inline power, and EMERGENCY_PARSER for a fast stop. Pausing ends the queued moves first. After a stop the position has to be confirmed. Jobs can be stored on the memory card (SDSUPPORT); a job from the card can be stopped but not paused.",
            gcode::MARLIN,
            Some((Dialect::Marlin, SimDialect::Marlin)),
            |p| {
                p.power_scale = 255.0;
                p.transfer = TransferMode::PingPong;
                p.buffer_size = 96;
            },
        ),
        make(
            "smoothieware",
            "Smoothieware",
            with(&[]),
            &net,
            levels(&[Encode, Raster, Arcs, Stream, Home, Jog, Frame, UserOrigin, PauseResume, TestFire], &[Pointer]),
            "The laser module uses S from 0 to 1 unless it is configured otherwise.",
            gcode::SMOOTHIE,
            Some((Dialect::Smoothie, SimDialect::Smoothie)),
            |p| {
                p.power_scale = 1.0;
                p.transfer = TransferMode::PingPong;
            },
        ),
        make(
            "linuxcnc",
            "LinuxCNC (file export)",
            [C::AirAssist, C::Arcs, C::GrayscaleRaster, C::ZAxis].into(),
            &[T::File],
            levels(&[Encode, Raster, Arcs], &[]),
            "Writes an .ngc file. LinuxCNC runs it; this program does not control the machine.",
            gcode::LINUXCNC,
            None,
            none,
        ),
        make(
            "custom-gcode",
            "Custom G-code",
            with(&[]),
            &[T::Serial, T::Tcp, T::Udp, T::Http, T::Simulator],
            levels(&[], &[Encode, Raster, Arcs, Stream, Home, Jog, Frame, UserOrigin, PauseResume, TestFire, Pointer]),
            "Uses the G-code profile named in the device options and expects `ok` after every line. Test a new profile in the simulator first.",
            gcode::GENERIC,
            Some((Dialect::Plain, SimDialect::Generic)),
            |p| p.transfer = TransferMode::PingPong,
        ),
        make(
            "simulator",
            "SIMULATOR",
            with(&[C::VariablePower, C::Settings, C::ControllerFiles, C::Pointer, C::ZAxis]),
            &[T::Simulator],
            levels(
                &[Encode, Raster, Arcs, Stream, ControllerFiles, Home, Jog, Frame, UserOrigin, PauseResume, TestFire, Pointer, Settings],
                &[],
            ),
            "A GRBL-like machine inside this program. Nothing moves and nothing burns.",
            gcode::GRBL_DYNAMIC,
            grbl,
            |p| p.connection = Connection::Simulator,
        ),
        Box::new(FakeAdapter::new()),
        unavailable("offline", "Design only", "no device is chosen; select or create one to make output"),
    ];
    let closed = |what: &str| {
        format!(
            "{what} No public specification from the vendor is available to this project, and no hardware to verify an implementation. Needed: protocol documentation that may be used, and a test machine."
        )
    };
    for (id, name, what) in [
        ("ruida", "Ruida", "The controller takes a binary job format over USB and UDP that the vendor does not publish."),
        ("trocen", "Trocen", "The controller takes a proprietary binary job format."),
        ("topwisdom", "TopWisdom", "The controller takes a proprietary binary job format."),
        (
            "jcz-ezcad",
            "JCZ / EZCAD galvo",
            "The galvo card is driven through the vendor's own USB driver and library with binary commands; G-code does not apply.",
        ),
        (
            "bsl-galvo",
            "BSL galvo",
            "The galvo card is driven through the vendor's own library with binary commands; G-code does not apply.",
        ),
        ("xtool", "xTool", "The machines use a vendor-specific network interface and job container around the motion data."),
        ("emblaser", "Emblaser", "The machines expect the vendor's own connection and job handling."),
        ("fabkit", "FABkit", "The connection and job handling of this device are vendor-specific."),
        ("cubiio", "Cubiio", "The connection and job handling of this device are vendor-specific."),
        ("cancam", "Cancam", "The connection and job handling of this device are vendor-specific."),
        ("ilaser", "iLaser", "The connection and job handling of this device are vendor-specific."),
        (
            "gerbil-stm",
            "Gerbil STM",
            "How far this firmware follows the GRBL 1.1 interface is not established, so using the GRBL adapter for it would be a guess.",
        ),
    ] {
        v.push(unavailable(id, name, &closed(what)));
    }
    v
}
pub fn adapter(id: &str) -> Result<Box<dyn Adapter>, AdapterError> {
    registry().into_iter().find(|a| a.descriptor().id == id).ok_or_else(|| AdapterError::Unknown(id.into()))
}
pub fn new_profile(id: &str) -> Result<DeviceProfile, AdapterError> {
    adapter(id)?.new_profile()
}
/// Encodes with the adapter of `device`.
pub fn encode(
    plan: &ToolpathPlan,
    device: &DeviceProfile,
    profiles: &ProfileSet,
    options: &EncodeOptions,
) -> Result<ControllerJob, AdapterError> {
    adapter(&device.adapter)?.encode(plan, device, profiles, options)
}
/// Session for `device` on the system clock. Call `connect` on it to open the connection.
pub fn session(device: &DeviceProfile, profiles: &ProfileSet, options: SessionOptions) -> Result<(Session, Receiver<Event>), AdapterError> {
    let a = adapter(&device.adapter)?;
    if let Some(e) = blocker(a.descriptor()) {
        return Err(e);
    }
    check_profile(device)?;
    a.session(device, profiles, options, Arc::new(SystemClock::new()))
}
/// Rejects values that would make a device unsafe or unusable.
pub fn check_profile(d: &DeviceProfile) -> Result<(), AdapterError> {
    let l = &d.limits;
    let positive = [
        ("width", d.width),
        ("height", d.height),
        ("power scale", d.power_scale),
        ("maximum X speed", l.max_speed_x),
        ("maximum Y speed", l.max_speed_y),
        ("acceleration", l.acceleration),
        ("rapid speed", l.rapid_speed),
        ("jog speed", l.jog_speed),
        ("frame speed", l.frame_speed),
    ];
    for (n, v) in positive {
        if !(v.is_finite() && v > 0.0) {
            return Err(AdapterError::Profile(format!("the {n} must be greater than zero")));
        }
    }
    if !(16..=65_536).contains(&d.buffer_size) {
        return Err(AdapterError::Profile("the receive buffer must be 16 to 65536 bytes".into()));
    }
    if d.name.trim().is_empty() {
        return Err(AdapterError::Profile("the device needs a name".into()));
    }
    Ok(())
}
const PROFILE_VERSION: u32 = 1;
#[derive(Serialize, Deserialize)]
struct ProfileFile {
    format: String,
    version: u32,
    profile: DeviceProfile,
}
pub fn export_profile(d: &DeviceProfile) -> Result<String, AdapterError> {
    let f = ProfileFile { format: "taglio-device".into(), version: PROFILE_VERSION, profile: d.clone() };
    serde_json::to_string_pretty(&f).map_err(|e| AdapterError::Profile(e.to_string()))
}
/// Reads an exported profile. It gets a new identity and stays offline until it is configured here,
/// because a port name from another computer means nothing.
pub fn import_profile(json: &str) -> Result<DeviceProfile, AdapterError> {
    let v: serde_json::Value = serde_json::from_str(json).map_err(|e| AdapterError::Profile(e.to_string()))?;
    if v["format"] != "taglio-device" {
        return Err(AdapterError::Profile("this is not a device profile".into()));
    }
    if v["version"].as_u64() != Some(PROFILE_VERSION as u64) {
        return Err(AdapterError::Profile(format!("version {} is not supported", v["version"])));
    }
    let f: ProfileFile = serde_json::from_value(v).map_err(|e| AdapterError::Profile(e.to_string()))?;
    let mut p = f.profile;
    adapter(&p.adapter)?;
    check_profile(&p)?;
    p.id = taglio_document::DeviceId::new();
    p.connection = Connection::Offline;
    p.home_on_connect = false;
    Ok(p)
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Discovered {
    pub port: PortInfo,
    /// Suggested adapter, if the controller identified itself.
    pub adapter: Option<String>,
    pub banner: Option<String>,
    pub error: Option<String>,
}
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct ProbeOptions {
    pub baud: u32,
    pub wait: Duration,
}
impl Default for ProbeOptions {
    fn default() -> Self {
        Self { baud: 115_200, wait: Duration::from_secs(3) }
    }
}
/// Lists serial ports. With `probe`, each is opened to read the start-up message. Opening a port can
/// restart the board behind it, so ask the user before probing.
pub fn discover(probe: Option<ProbeOptions>) -> Result<Vec<Discovered>, TransportError> {
    let ports = transport::list_ports()?;
    let look = |port: PortInfo| {
        let mut d = Discovered { port, adapter: None, banner: None, error: None };
        if let Some(o) = probe {
            match identify(&mut Serial::new(&d.port.name, o.baud, true, false), o.wait) {
                Ok(Some((a, b))) => (d.adapter, d.banner) = (Some(a), Some(b)),
                Ok(None) => {}
                Err(e) => d.error = Some(e.to_string()),
            }
        }
        d
    };
    Ok(ports.into_iter().map(look).collect())
}
/// Reads the start-up message. If there is none, sends `?`, GRBL's status request, which moves nothing.
pub fn identify(t: &mut dyn Transport, wait: Duration) -> Result<Option<(String, String)>, TransportError> {
    t.open()?;
    let mut found = None;
    let r = (|| {
        for asked in [false, true] {
            if asked {
                t.write_realtime(b'?')?;
            }
            // Boot messages can come before the interesting line.
            for _ in 0..20 {
                let Some(l) = t.read_line(wait / 2)? else { break };
                let low = l.to_ascii_lowercase();
                let id = if low.contains("fluidnc") || low.contains("grblhal") {
                    "fluidnc"
                } else if l.starts_with("Grbl ") || l.starts_with('<') && l.ends_with('>') {
                    "grbl"
                } else if l.starts_with("Smoothie") {
                    "smoothieware"
                } else if low.contains("marlin") || l == "start" {
                    "marlin"
                } else {
                    continue;
                };
                found = Some((id.to_owned(), l));
                return Ok(());
            }
        }
        Ok(())
    })();
    t.close();
    r.map(|_| found)
}
/// Table of adapters and operations for the documentation.
pub fn support_matrix_markdown() -> String {
    let all = registry();
    let mut s = String::from(
        "# Device support\n\nGenerated from the adapter registry. No adapter has been verified on hardware.\n\n- **sim**: tested against the built-in simulator only\n- **exp**: experimental, from public documentation, untested\n- **-**: not supported\n\n| Device |",
    );
    for k in OperationKind::ALL {
        s.push_str(&format!(" {k:?} |"));
    }
    s.push_str("\n|---|");
    s.push_str(&"---|".repeat(OperationKind::ALL.len()));
    s.push('\n');
    for a in all.iter().map(|a| a.descriptor()).filter(|d| d.is_supported()) {
        s.push_str(&format!("| {} (`{}`) |", a.name, a.id));
        for k in OperationKind::ALL {
            s.push_str(match a.support.get(&k) {
                Some(SupportLevel::HardwareVerified) => " hardware |",
                Some(SupportLevel::SimulatorTested) => " sim |",
                Some(SupportLevel::Experimental) => " exp |",
                _ => " - |",
            });
        }
        s.push('\n');
    }
    s.push_str("\n## Notes\n\n");
    for a in all.iter().map(|a| a.descriptor()).filter(|d| d.is_supported()) {
        s.push_str(&format!("- **{}**: {}\n", a.name, a.notes));
    }
    s.push_str("\n## Not supported\n\n| Device | Blocker |\n|---|---|\n");
    for a in all.iter().map(|a| a.descriptor()).filter(|d| !d.is_supported()) {
        s.push_str(&format!("| {} (`{}`) | {} |\n", a.name, a.id, a.notes));
    }
    s
}
