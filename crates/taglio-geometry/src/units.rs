//! Explicit unit types so that speed, power and length cannot be mixed by accident.
use serde::{Deserialize, Serialize};

macro_rules! unit {
    ($(#[$m:meta])* $n:ident) => {
        $(#[$m])*
        #[derive(Debug, Clone, Copy, PartialEq, PartialOrd, Default, Serialize, Deserialize)]
        #[serde(transparent)]
        pub struct $n(pub f64);
        impl $n {
            pub fn get(self) -> f64 { self.0 }
        }
    };
}
unit!(
    /// Length in millimetres.
    Mm
);
unit!(
    /// Speed in millimetres per second.
    MmPerSec
);
unit!(
    /// Acceleration in millimetres per second squared.
    MmPerSec2
);
unit!(
    /// Laser power, 0 to 100 percent.
    Percent
);
unit!(
    /// Time in milliseconds.
    Millis
);
unit!(
    /// Angle in degrees, counter-clockwise.
    Degrees
);

impl MmPerSec {
    pub fn per_minute(self) -> f64 {
        self.0 * 60.0
    }
}
impl Percent {
    /// Fraction 0..=1, or an error message for out-of-range values. Never clamps silently.
    pub fn fraction(self) -> Result<f64, String> {
        if self.0.is_finite() && (0.0..=100.0).contains(&self.0) {
            Ok(self.0 / 100.0)
        } else {
            Err(format!("power {} % is outside 0-100 %", self.0))
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
pub enum LengthUnit {
    #[default]
    Millimetres,
    Inches,
}
impl LengthUnit {
    pub fn from_mm(self, v: f64) -> f64 {
        match self {
            Self::Millimetres => v,
            Self::Inches => v / 25.4,
        }
    }
    pub fn to_mm(self, v: f64) -> f64 {
        match self {
            Self::Millimetres => v,
            Self::Inches => v * 25.4,
        }
    }
    pub fn suffix(self) -> &'static str {
        match self {
            Self::Millimetres => "mm",
            Self::Inches => "in",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
pub enum SpeedUnit {
    #[default]
    MmPerSec,
    MmPerMin,
    InchPerSec,
    InchPerMin,
}
impl SpeedUnit {
    fn factor(self) -> f64 {
        match self {
            Self::MmPerSec => 1.0,
            Self::MmPerMin => 60.0,
            Self::InchPerSec => 1.0 / 25.4,
            Self::InchPerMin => 60.0 / 25.4,
        }
    }
    pub fn display(self, v: MmPerSec) -> f64 {
        v.0 * self.factor()
    }
    pub fn parse(self, v: f64) -> MmPerSec {
        MmPerSec(v / self.factor())
    }
    pub fn suffix(self) -> &'static str {
        match self {
            Self::MmPerSec => "mm/s",
            Self::MmPerMin => "mm/min",
            Self::InchPerSec => "in/s",
            Self::InchPerMin => "in/min",
        }
    }
}
