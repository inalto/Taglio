//! Moving the next part under the laser.
use crate::{Result, invalid};
use serde::{Deserialize, Serialize};
use taglio_document::{Axis, FeederSettings};

#[derive(Debug, Clone, PartialEq, thiserror::Error, Serialize, Deserialize)]
pub enum FeederError {
    #[error("the feeder is jammed; clear it and check the position of the parts")]
    Jam,
    #[error("the feeder is empty; load parts")]
    Empty,
    #[error("the feeder did not finish in time; check its power and connection")]
    Timeout,
    #[error("feeder fault: {0}")]
    Other(String),
}
/// What the mechanism can do.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct FeederLimits {
    /// Longest single movement in millimetres.
    pub max_distance: f64,
    pub max_speed: f64,
}
impl Default for FeederLimits {
    fn default() -> Self {
        Self { max_distance: 2000.0, max_speed: 500.0 }
    }
}
/// One movement of the feeder. Negative distances feed backwards.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct FeedMove {
    pub axis: Axis,
    pub distance: f64,
    pub speed: f64,
}
impl FeedMove {
    pub fn seconds(&self) -> f64 {
        self.distance.abs() / self.speed
    }
}
/// Check settings. The feeder must not use an axis that draws the job.
pub fn validate(s: &FeederSettings, l: &FeederLimits) -> Result<FeedMove> {
    if !(s.distance.is_finite() && s.distance.abs() >= 0.01 && s.distance.abs() <= l.max_distance) {
        return invalid(format!("the feed distance must be 0.01 to {} mm", l.max_distance));
    }
    if !(s.speed > 0.0 && s.speed <= l.max_speed) {
        return invalid(format!("the feed speed must be above zero and at most {} mm/s", l.max_speed));
    }
    if !(1..=1000).contains(&s.repeats) {
        return invalid("the feeder needs 1 to 1000 movements per part");
    }
    if !(0.0..=600_000.0).contains(&s.settle_ms) {
        return invalid("the settling time must be 0 to 600 s");
    }
    Ok(FeedMove { axis: s.axis, distance: s.distance, speed: s.speed })
}
/// A part feeder. `advance` returns after the movement has finished.
pub trait Feeder {
    fn name(&self) -> &str;
    fn advance(&mut self, m: &FeedMove) -> std::result::Result<(), FeederError>;
}
/// SIMULATOR: counts movements and fails on request.
#[derive(Debug, Clone, Default)]
pub struct SimulatedFeeder {
    pub position: f64,
    pub moves: u32,
    /// Faults by number of the call (starting at 0) in which they occur.
    pub faults: std::collections::BTreeMap<u32, FeederError>,
    calls: u32,
}
impl Feeder for SimulatedFeeder {
    fn name(&self) -> &str {
        "SIMULATOR feeder"
    }
    fn advance(&mut self, m: &FeedMove) -> std::result::Result<(), FeederError> {
        let call = self.calls;
        self.calls += 1;
        if let Some(f) = self.faults.remove(&call) {
            return Err(f);
        }
        self.position += m.distance;
        self.moves += 1;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn settings_are_checked() {
        let (s, l) = (FeederSettings::default(), FeederLimits::default());
        let m = validate(&s, &l).unwrap();
        assert_eq!((m.distance, m.seconds()), (50.0, 2.5));
        for bad in [
            FeederSettings { distance: 0.0, ..s.clone() },
            FeederSettings { distance: 5000.0, ..s.clone() },
            FeederSettings { distance: f64::NAN, ..s.clone() },
            FeederSettings { speed: 0.0, ..s.clone() },
            FeederSettings { speed: 501.0, ..s.clone() },
            FeederSettings { repeats: 0, ..s.clone() },
            FeederSettings { settle_ms: -1.0, ..s },
        ] {
            assert!(validate(&bad, &l).is_err(), "{bad:?}");
        }
        let mut f = SimulatedFeeder::default();
        f.faults.insert(1, FeederError::Jam);
        assert!(f.name().contains("SIMULATOR"));
        assert_eq!([f.advance(&m), f.advance(&m), f.advance(&m)], [Ok(()), Err(FeederError::Jam), Ok(())]);
        assert_eq!((f.position, f.moves), (100.0, 2));
    }
}
