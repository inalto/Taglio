//! Versioned G-code profiles with inheritance.
//!
//! The built-in profiles follow the public documentation of GRBL 1.1, Marlin, Smoothieware and
//! LinuxCNC. None has been verified on hardware.
use super::template::{Template, TemplateDiagnostic, Var};
use crate::lex;
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

pub const PROFILE_VERSION: u32 = 1;

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Slot {
    OnConnect,
    Home,
    FocusZ,
    UserStart,
    UserEnd,
    ToolOn,
    ToolOff,
    ToolChange,
    FireOn,
    FireOff,
    AirOn,
    AirOff,
    LayerStart,
    LayerEnd,
    Pierce,
    CutMove,
    ArcCw,
    ArcCcw,
    RasterMove,
    RapidMove,
    SafeRapid,
    Abort,
    Pause,
    Resume,
    JobEnd,
    GetPosition,
    Dwell,
    ProbeZ,
    ZeroAll,
    ZeroX,
    ZeroY,
    ZeroZ,
}
impl Slot {
    pub const ALL: [Slot; 32] = [
        Slot::OnConnect,
        Slot::Home,
        Slot::FocusZ,
        Slot::UserStart,
        Slot::UserEnd,
        Slot::ToolOn,
        Slot::ToolOff,
        Slot::ToolChange,
        Slot::FireOn,
        Slot::FireOff,
        Slot::AirOn,
        Slot::AirOff,
        Slot::LayerStart,
        Slot::LayerEnd,
        Slot::Pierce,
        Slot::CutMove,
        Slot::ArcCw,
        Slot::ArcCcw,
        Slot::RasterMove,
        Slot::RapidMove,
        Slot::SafeRapid,
        Slot::Abort,
        Slot::Pause,
        Slot::Resume,
        Slot::JobEnd,
        Slot::GetPosition,
        Slot::Dwell,
        Slot::ProbeZ,
        Slot::ZeroAll,
        Slot::ZeroX,
        Slot::ZeroY,
        Slot::ZeroZ,
    ];
    pub fn name(self) -> String {
        serde_json::to_value(self).ok().and_then(|v| v.as_str().map(str::to_owned)).unwrap_or_default()
    }
    /// Sent on their own by the session, so single real-time characters are allowed.
    fn realtime(self) -> bool {
        matches!(self, Slot::Abort | Slot::Pause | Slot::Resume | Slot::GetPosition)
    }
}
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum Units {
    Mm,
    Inch,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum TimeUnit {
    Seconds,
    Milliseconds,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum FeedUnit {
    PerMinute,
    PerSecond,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum PowerMode {
    /// M3.
    Constant,
    /// M4 for blocks that ask for variable power, M3 for the others.
    Dynamic,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum LineEnding {
    Lf,
    CrLf,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum CommentStyle {
    None,
    Semicolon,
    Parentheses,
}
macro_rules! settings {
    ($($(#[$m:meta])* $f:ident: $t:ty = $d:expr),* $(,)?) => {
        /// Effective settings after inheritance.
        #[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
        pub struct GcodeSettings { $($(#[$m])* pub $f: $t),* }
        impl Default for GcodeSettings {
            fn default() -> Self { Self { $($f: $d),* } }
        }
        /// Settings a profile states itself; `None` takes the parent's value.
        #[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
        #[serde(default, deny_unknown_fields)]
        pub struct SettingsOverride { $(#[serde(skip_serializing_if = "Option::is_none")] pub $f: Option<$t>),* }
        impl SettingsOverride {
            fn over(self, parent: Self) -> Self { Self { $($f: self.$f.or(parent.$f)),* } }
            pub fn effective(&self) -> GcodeSettings {
                let d = GcodeSettings::default();
                GcodeSettings { $($f: self.$f.clone().unwrap_or(d.$f)),* }
            }
        }
    };
}
settings! {
    decimals: u8 = 3,
    power_decimals: u8 = 1,
    units: Units = Units::Mm,
    /// Incremental coordinates (G91).
    relative: bool = false,
    dwell_unit: TimeUnit = TimeUnit::Seconds,
    feed_unit: FeedUnit = FeedUnit::PerMinute,
    power_mode: PowerMode = PowerMode::Constant,
    line_ending: LineEnding = LineEnding::Lf,
    comments: CommentStyle = CommentStyle::Semicolon,
    /// `N` words and XOR checksums as documented by Marlin.
    line_numbers: bool = false,
    /// Drop `{x?}`-style words whose value has not changed.
    modal_suppression: bool = true,
    /// Also drop a repeated G0/G1/G2/G3.
    modal_motion: bool = false,
    /// `?`, `!`, `~` and bytes above 127 act immediately and must not occur inside lines.
    realtime_characters: bool = false,
    max_line_length: usize = 255,
    /// Extra modal words after units and distance mode.
    preamble: String = String::new(),
    /// Coordinate system for machine coordinates; empty if the controller has none.
    machine_system: String = String::new(),
    /// Coordinate system that holds the user origin.
    user_system: String = String::new(),
    file_extension: String = "gcode".into(),
}
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct GcodeProfile {
    pub version: u32,
    pub name: String,
    #[serde(default)]
    pub description: String,
    /// Name of the parent profile.
    #[serde(default)]
    pub inherits: Option<String>,
    #[serde(default)]
    pub settings: SettingsOverride,
    /// Own blocks. An empty string removes the parent's block.
    #[serde(default)]
    pub blocks: BTreeMap<Slot, String>,
}
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct ProfileDiagnostic {
    pub slot: Option<Slot>,
    pub line: usize,
    pub column: usize,
    pub message: String,
}
impl std::fmt::Display for ProfileDiagnostic {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self.slot {
            Some(s) => write!(f, "{} line {}, column {}: {}", s.name(), self.line, self.column, self.message),
            None => f.write_str(&self.message),
        }
    }
}
#[derive(Debug, Clone, PartialEq, thiserror::Error)]
pub enum ProfileError {
    #[error("the G-code profile '{0}' does not exist")]
    Unknown(String),
    #[error("the profiles inherit from each other in a circle: {}", .0.join(" -> "))]
    Cycle(Vec<String>),
    #[error("profile version {0} is newer than this program supports ({PROFILE_VERSION})")]
    Version(u32),
    #[error("not a G-code profile: {0}")]
    Format(String),
    #[error("'{0}' is a built-in profile; save the copy under another name")]
    BuiltIn(String),
    #[error("the G-code profile '{name}' is not valid: {}", .problems.iter().map(|p| p.to_string()).collect::<Vec<_>>().join("; "))]
    Invalid { name: String, problems: Vec<ProfileDiagnostic> },
}
impl GcodeProfile {
    pub fn new(name: impl Into<String>, inherits: Option<&str>) -> Self {
        Self {
            version: PROFILE_VERSION,
            name: name.into(),
            description: String::new(),
            inherits: inherits.map(Into::into),
            settings: Default::default(),
            blocks: Default::default(),
        }
    }
    pub fn import(json: &str) -> Result<Self, ProfileError> {
        #[derive(Deserialize)]
        struct Version {
            version: u32,
        }
        let v: Version = serde_json::from_str(json).map_err(|e| ProfileError::Format(e.to_string()))?;
        if v.version == 0 || v.version > PROFILE_VERSION {
            return Err(ProfileError::Version(v.version));
        }
        serde_json::from_str(json).map_err(|e| ProfileError::Format(e.to_string()))
    }
    pub fn export(&self) -> String {
        serde_json::to_string_pretty(self).unwrap_or_default()
    }
    pub fn block(&self, s: Slot) -> &str {
        self.blocks.get(&s).map_or("", |b| b)
    }
    /// Problems of a profile whose inheritance is already resolved.
    pub fn validate(&self) -> Vec<ProfileDiagnostic> {
        let s = self.settings.effective();
        let mut out = vec![];
        let mut general = |bad: bool, m: &str| {
            if bad {
                out.push(ProfileDiagnostic { slot: None, line: 0, column: 0, message: m.into() });
            }
        };
        general(self.name.trim().is_empty(), "the profile needs a name");
        general(s.decimals > 6 || s.power_decimals > 6, "at most 6 decimals are supported");
        general(s.decimals < 2, "coordinates need at least 2 decimals");
        general(s.max_line_length < 40, "the maximum line length must be at least 40");
        general(
            s.file_extension.is_empty() || !s.file_extension.chars().all(|c| c.is_ascii_alphanumeric()),
            "the file extension must be letters and digits",
        );
        for (n, v) in [("preamble", &s.preamble), ("machine_system", &s.machine_system), ("user_system", &s.user_system)] {
            general(
                v.contains(['\n', '\r']) || !v.is_empty() && lex::classify(v) != lex::LineClass::Other,
                &format!("{n} may only contain modal words on one line"),
            );
        }
        general(s.machine_system.is_empty() != s.user_system.is_empty(), "machine_system and user_system must be set together");
        for slot in Slot::ALL {
            let src = self.block(slot);
            let mut at = |line, column, message: String| out.push(ProfileDiagnostic { slot: Some(slot), line, column, message });
            let t = match Template::parse(src) {
                Ok(t) => t,
                Err(e) => {
                    e.into_iter().for_each(|TemplateDiagnostic { line, column, message }| at(line, column, message));
                    continue;
                }
            };
            for (li, l) in src.lines().enumerate() {
                let bad = l.chars().position(|c| {
                    !slot.realtime()
                        && (c.is_control() && c != '\t'
                            || s.realtime_characters && (matches!(c, '?' | '!' | '~') && !in_braces(l, c) || !c.is_ascii()))
                });
                if let Some(c) = bad {
                    at(li + 1, c + 1, "this character acts immediately on the controller and is not allowed here".into());
                }
            }
            let need = |v: Var| !t.uses(v);
            let power = t.uses(Var::Power) || t.uses(Var::Rpm);
            let mut must = |bad: bool, m: &str| {
                if bad {
                    at(1, 1, m.into());
                }
            };
            use Slot::*;
            match slot {
                CutMove | RasterMove | RapidMove => {
                    must(need(Var::X) || need(Var::Y), "the block must use {x} and {y}");
                    must(slot != RapidMove && !power, "the block must use {power}");
                }
                ArcCw | ArcCcw if !t.is_empty() => {
                    must(
                        [Var::X, Var::Y, Var::I, Var::J].into_iter().any(need) || !power,
                        "the block must use {x}, {y}, {i}, {j} and {power}",
                    );
                }
                SafeRapid if !t.is_empty() => must(need(Var::X) || need(Var::Y), "the block must use {x} and {y}"),
                FireOn | Pierce if !t.is_empty() => must(!power, "the block must use {power}"),
                ToolOff => must(t.is_empty(), "the block that switches the beam off is missing"),
                Dwell | Pause if !t.is_empty() => {}
                _ => {}
            }
            let beam_free = matches!(
                slot,
                RapidMove
                    | SafeRapid
                    | FocusZ
                    | ToolOn
                    | ToolOff
                    | FireOff
                    | Home
                    | OnConnect
                    | AirOn
                    | AirOff
                    | Dwell
                    | ProbeZ
                    | ZeroAll
                    | ZeroX
                    | ZeroY
                    | ZeroZ
                    | Pause
                    | Abort
                    | JobEnd
                    | GetPosition
            );
            if beam_free {
                let literal = src.lines().any(|l| {
                    l.split_whitespace().any(|w| w.strip_prefix(['S', 's']).and_then(|n| n.parse::<f64>().ok()).is_some_and(|v| v != 0.0))
                });
                must(power || literal, "this block must not set laser power");
            }
            if beam_free && slot != ToolOn {
                let on =
                    src.lines().filter_map(|l| lex::words(l).ok()).flatten().any(|(l, v)| l == 'M' && (lex::is(v, 3.0) || lex::is(v, 4.0)));
                must(on, "this block must not switch the laser on");
            }
        }
        out
    }
}
/// `?` is also the omission mark inside a variable.
fn in_braces(l: &str, c: char) -> bool {
    c == '?' && l.matches('?').count() == l.matches("?}").count()
}
/// The profiles known to the program: built-in ones plus the user's.
#[derive(Debug, Clone)]
pub struct ProfileSet {
    profiles: BTreeMap<String, GcodeProfile>,
}
impl Default for ProfileSet {
    fn default() -> Self {
        Self::builtin()
    }
}
impl ProfileSet {
    pub fn builtin() -> Self {
        Self { profiles: builtin_profiles().into_iter().map(|p| (p.name.clone(), p)).collect() }
    }
    pub fn names(&self) -> impl Iterator<Item = &str> {
        self.profiles.keys().map(|s| s.as_str())
    }
    pub fn get(&self, name: &str) -> Option<&GcodeProfile> {
        self.profiles.get(name)
    }
    pub fn is_builtin(name: &str) -> bool {
        BUILTIN.contains(&name)
    }
    /// Adds or replaces a user profile after checking it together with its parents.
    pub fn insert(&mut self, p: GcodeProfile) -> Result<(), ProfileError> {
        if Self::is_builtin(&p.name) {
            return Err(ProfileError::BuiltIn(p.name));
        }
        let mut next = self.clone();
        next.profiles.insert(p.name.clone(), p.clone());
        next.resolve(&p.name)?;
        // A changed parent must not break its children.
        for n in next.profiles.keys() {
            if self.resolve(n).is_ok() {
                next.resolve(n)?;
            }
        }
        *self = next;
        Ok(())
    }
    pub fn resolve(&self, name: &str) -> Result<GcodeProfile, ProfileError> {
        self.resolve_profile(self.get(name).ok_or_else(|| ProfileError::Unknown(name.into()))?)
    }
    /// Self-contained copy of `p` with everything inherited filled in, validated.
    pub fn resolve_profile(&self, p: &GcodeProfile) -> Result<GcodeProfile, ProfileError> {
        if p.version == 0 || p.version > PROFILE_VERSION {
            return Err(ProfileError::Version(p.version));
        }
        let (mut out, mut path) = (p.clone(), vec![p.name.clone()]);
        while let Some(parent) = out.inherits.take() {
            let seen = path.contains(&parent);
            path.push(parent.clone());
            if seen {
                return Err(ProfileError::Cycle(path));
            }
            let q = self.get(&parent).ok_or(ProfileError::Unknown(parent))?;
            out.settings = out.settings.over(q.settings.clone());
            for (k, v) in &q.blocks {
                out.blocks.entry(*k).or_insert_with(|| v.clone());
            }
            out.inherits = q.inherits.clone();
        }
        let problems = out.validate();
        if problems.is_empty() { Ok(out) } else { Err(ProfileError::Invalid { name: out.name, problems }) }
    }
}
pub const GRBL_DYNAMIC: &str = "GRBL 1.1 laser (M4)";
pub const GRBL_CONSTANT: &str = "GRBL constant power (M3)";
pub const MARLIN: &str = "Marlin inline";
pub const SMOOTHIE: &str = "Smoothieware";
pub const LINUXCNC: &str = "LinuxCNC";
pub const GENERIC: &str = "Generic G-code";
const BUILTIN: [&str; 6] = [GRBL_DYNAMIC, GRBL_CONSTANT, MARLIN, SMOOTHIE, LINUXCNC, GENERIC];

pub fn builtin_profiles() -> Vec<GcodeProfile> {
    let make = |name: &str, inherits: Option<&str>, description: &str, settings: SettingsOverride, blocks: &[(Slot, &str)]| GcodeProfile {
        description: description.into(),
        settings,
        blocks: blocks.iter().map(|(k, v)| (*k, (*v).to_owned())).collect(),
        ..GcodeProfile::new(name, inherits)
    };
    use Slot::*;
    let generic = make(
        GENERIC,
        None,
        "Plain RS-274 words, M3/M5 with S power, no coordinate systems. For file export and as a parent for own profiles.",
        Default::default(),
        &[
            (ToolOn, "{laser_mode} S0"),
            (ToolOff, "M5 S0"),
            (FireOn, "G1 F{feed}\nM3 S{power}"),
            (FireOff, "M5 S0"),
            (AirOn, "M8"),
            (AirOff, "M9"),
            (Pierce, "G1 F{feed}\nM3 S{power}\nG4 P{dwell}\nM5 S0"),
            (CutMove, "G1 X{x?} Y{y?} S{power?} F{feed?}"),
            (RasterMove, "G1 X{x?} Y{y?} S{power?} F{feed?}"),
            (ArcCw, "G2 X{x} Y{y} I{i} J{j} S{power?} F{feed?}"),
            (ArcCcw, "G3 X{x} Y{y} I{i} J{j} S{power?} F{feed?}"),
            (RapidMove, "G0 X{x?} Y{y?} S0"),
            (SafeRapid, "G0 X{x?} Y{y?} S0"),
            (FocusZ, "G0 Z{z} S0"),
            (Dwell, "G4 P{dwell}"),
            (ProbeZ, "G38.2 Z{probe_z} F{feed}"),
            (ZeroAll, "G92 X0 Y0"),
            (ZeroX, "G92 X0"),
            (ZeroY, "G92 Y0"),
            (ZeroZ, "G92 Z0"),
            (Home, "G28"),
            (JobEnd, "M2"),
        ],
    );
    let grbl = make(
        GRBL_DYNAMIC,
        Some(GENERIC),
        "GRBL 1.1 with laser mode ($32=1). M4 scales power with speed; the user origin is stored in G55.",
        SettingsOverride {
            power_mode: Some(PowerMode::Dynamic),
            modal_motion: Some(true),
            realtime_characters: Some(true),
            max_line_length: Some(79),
            preamble: Some("G17 G94".into()),
            machine_system: Some("G54".into()),
            user_system: Some("G55".into()),
            ..Default::default()
        },
        &[
            (Home, "$H"),
            (Pause, "!"),
            (Resume, "~"),
            (Abort, "\u{18}"),
            (GetPosition, "?"),
            (ZeroAll, "G10 L20 P2 X0 Y0"),
            (ZeroX, "G10 L20 P2 X0"),
            (ZeroY, "G10 L20 P2 Y0"),
            (ZeroZ, "G10 L20 P2 Z0"),
        ],
    );
    let grbl_m3 = make(
        GRBL_CONSTANT,
        Some(GRBL_DYNAMIC),
        "GRBL 1.1 with M3 only: power does not follow the speed.",
        SettingsOverride { power_mode: Some(PowerMode::Constant), ..Default::default() },
        &[],
    );
    let marlin = make(
        MARLIN,
        Some(GENERIC),
        "Marlin 2.x with LASER_FEATURE and inline power. S is PWM 0-255 by default.",
        SettingsOverride {
            power_decimals: Some(0),
            dwell_unit: Some(TimeUnit::Milliseconds),
            power_mode: Some(PowerMode::Dynamic),
            max_line_length: Some(95),
            modal_suppression: Some(false),
            ..Default::default()
        },
        &[
            (ToolOn, "{laser_mode} I S0"),
            (ToolOff, "M5"),
            (FireOn, "M3 S{power}"),
            (FireOff, "M5"),
            (Pierce, "M400\nM3 S{power}\nG4 P{dwell}\nM5"),
            (RapidMove, "G0 X{x?} Y{y?} F{feed?} S0"),
            (SafeRapid, "G0 X{x?} Y{y?} F{feed?} S0"),
            (Home, "G28 X Y"),
            (Pause, "M400\nM5"),
            (Abort, "M410\nM5"),
            (GetPosition, "M114"),
            (JobEnd, "M400\nM5"),
        ],
    );
    let smoothie = make(
        SMOOTHIE,
        Some(GENERIC),
        "Smoothieware laser module, S from 0 to laser_module_maximum_s_value (1 by default).",
        SettingsOverride {
            power_decimals: Some(4),
            dwell_unit: Some(TimeUnit::Milliseconds),
            realtime_characters: Some(true),
            machine_system: Some("G54".into()),
            user_system: Some("G55".into()),
            ..Default::default()
        },
        &[
            (Home, "G28.2"),
            (Pause, "!"),
            (Resume, "~"),
            (Abort, "\u{18}"),
            (GetPosition, "?"),
            (ZeroAll, "G10 L20 P2 X0 Y0"),
            (ZeroX, "G10 L20 P2 X0"),
            (ZeroY, "G10 L20 P2 Y0"),
            (ZeroZ, "G10 L20 P2 Z0"),
        ],
    );
    let linuxcnc = make(
        LINUXCNC,
        Some(GENERIC),
        "LinuxCNC program file. Power is the spindle S word; map it to the laser in HAL.",
        SettingsOverride {
            decimals: Some(4),
            comments: Some(CommentStyle::Parentheses),
            preamble: Some("G17 G94 G40 G49 G80 G64 P0.01".into()),
            machine_system: Some("G54".into()),
            user_system: Some("G55".into()),
            file_extension: Some("ngc".into()),
            ..Default::default()
        },
        &[(Home, ""), (ZeroAll, "G10 L20 P2 X0 Y0"), (ZeroX, "G10 L20 P2 X0"), (ZeroY, "G10 L20 P2 Y0"), (ZeroZ, "G10 L20 P2 Z0")],
    );
    vec![generic, grbl, grbl_m3, marlin, smoothie, linuxcnc]
}
