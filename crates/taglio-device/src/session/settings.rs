//! Controller settings (`$n=value`) as described in the public GRBL 1.1 documentation.
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

pub const SETTINGS_VERSION: u32 = 1;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
pub enum SettingKind {
    Integer,
    Number,
    Switch,
    /// One bit per axis or option.
    Mask,
}
#[derive(Debug, Clone, Copy, PartialEq, Serialize)]
pub struct SettingInfo {
    pub id: u16,
    pub name: &'static str,
    pub unit: &'static str,
    pub kind: SettingKind,
}
const fn info(id: u16, name: &'static str, unit: &'static str, kind: SettingKind) -> SettingInfo {
    SettingInfo { id, name, unit, kind }
}
use SettingKind::*;
pub const GRBL_SETTINGS: &[SettingInfo] = &[
    info(0, "Step pulse time", "us", Integer),
    info(1, "Step idle delay", "ms", Integer),
    info(2, "Step pulse invert", "", Mask),
    info(3, "Step direction invert", "", Mask),
    info(4, "Invert step enable pin", "", Switch),
    info(5, "Invert limit pins", "", Switch),
    info(6, "Invert probe pin", "", Switch),
    info(10, "Status report options", "", Mask),
    info(11, "Junction deviation", "mm", Number),
    info(12, "Arc tolerance", "mm", Number),
    info(13, "Report in inches", "", Switch),
    info(20, "Soft limits", "", Switch),
    info(21, "Hard limits", "", Switch),
    info(22, "Homing cycle", "", Switch),
    info(23, "Homing direction invert", "", Mask),
    info(24, "Homing locate feed rate", "mm/min", Number),
    info(25, "Homing search seek rate", "mm/min", Number),
    info(26, "Homing switch debounce delay", "ms", Integer),
    info(27, "Homing switch pull-off distance", "mm", Number),
    info(30, "Maximum spindle speed (power at 100 %)", "", Number),
    info(31, "Minimum spindle speed", "", Number),
    info(32, "Laser mode", "", Switch),
    info(100, "X steps", "steps/mm", Number),
    info(101, "Y steps", "steps/mm", Number),
    info(102, "Z steps", "steps/mm", Number),
    info(110, "X maximum rate", "mm/min", Number),
    info(111, "Y maximum rate", "mm/min", Number),
    info(112, "Z maximum rate", "mm/min", Number),
    info(120, "X acceleration", "mm/s2", Number),
    info(121, "Y acceleration", "mm/s2", Number),
    info(122, "Z acceleration", "mm/s2", Number),
    info(130, "X maximum travel", "mm", Number),
    info(131, "Y maximum travel", "mm", Number),
    info(132, "Z maximum travel", "mm", Number),
];
pub fn setting_info(id: u16) -> Option<&'static SettingInfo> {
    GRBL_SETTINGS.iter().find(|i| i.id == id)
}
/// Settings read from a controller; also the backup format.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct MachineSettings {
    pub version: u32,
    /// Version text of the controller they were read from.
    pub controller: String,
    pub simulator: bool,
    pub values: BTreeMap<u16, String>,
}
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct SettingChange {
    pub id: u16,
    pub name: String,
    pub from: Option<String>,
    pub to: String,
}
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum SettingsError {
    #[error("not a settings backup: {0}")]
    Format(String),
    #[error("the backup is from controller '{backup}', but '{connected}' is connected")]
    OtherController { backup: String, connected: String },
    #[error("setting ${0} does not exist on this controller")]
    Unknown(u16),
    #[error("'{value}' is not a valid value for ${id}")]
    Value { id: u16, value: String },
}
impl MachineSettings {
    pub fn number(&self, id: u16) -> Option<f64> {
        self.values.get(&id)?.parse().ok()
    }
    pub fn export(&self) -> String {
        serde_json::to_string_pretty(self).unwrap_or_default()
    }
    pub fn import(json: &str) -> Result<Self, SettingsError> {
        let s: Self = serde_json::from_str(json).map_err(|e| SettingsError::Format(e.to_string()))?;
        if s.version != SETTINGS_VERSION {
            return Err(SettingsError::Format(format!("unknown version {}", s.version)));
        }
        Ok(s)
    }
    /// What has to change to get from `self` to `target`.
    pub fn diff(&self, target: &Self) -> Vec<SettingChange> {
        let same = |a: &str, b: &str| a == b || matches!((a.parse::<f64>(), b.parse::<f64>()), (Ok(x), Ok(y)) if (x - y).abs() < 1e-9);
        let changed = target.values.iter().filter(|(id, v)| !self.values.get(id).is_some_and(|c| same(c, v)));
        changed
            .map(|(&id, v)| SettingChange {
                id,
                name: setting_info(id).map_or_else(|| format!("${id}"), |i| i.name.into()),
                from: self.values.get(&id).cloned(),
                to: v.clone(),
            })
            .collect()
    }
    /// Checks that `target` can be written to the controller `self` was read from.
    pub fn check_restore(&self, target: &Self) -> Result<Vec<SettingChange>, SettingsError> {
        if self.controller != target.controller || self.simulator != target.simulator {
            return Err(SettingsError::OtherController { backup: target.controller.clone(), connected: self.controller.clone() });
        }
        for (&id, v) in &target.values {
            if !self.values.contains_key(&id) {
                return Err(SettingsError::Unknown(id));
            }
            let n = v.parse::<f64>().ok().filter(|n| n.is_finite() && *n >= 0.0 && v.chars().all(|c| c.is_ascii_digit() || c == '.'));
            let ok = n.is_some_and(|n| match setting_info(id).map(|i| i.kind) {
                Some(Switch) => n == 0.0 || n == 1.0,
                Some(Integer | Mask) => n.fract() == 0.0,
                _ => true,
            });
            if !ok {
                return Err(SettingsError::Value { id, value: v.clone() });
            }
        }
        Ok(self.diff(target))
    }
}
