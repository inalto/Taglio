//! Turning the state of a game controller into jog requests. Reading the controller is up to the
//! application. Motion needs a held dead-man button, and releasing it always stops.
use crate::{Result, invalid};
use serde::{Deserialize, Serialize};

/// State of a controller as reported by the operating system.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct PadState {
    /// Sticks and triggers, -1..1.
    pub axes: Vec<f64>,
    pub buttons: Vec<bool>,
    pub connected: bool,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum PadAction {
    Home,
    Frame,
    Pause,
    Resume,
    Stop,
    SetOrigin,
}
#[derive(Debug, Clone, PartialEq)]
pub enum JogIntent {
    /// Keep moving with these speeds in mm/s until the next intent.
    Move {
        x: f64,
        y: f64,
        z: f64,
    },
    /// Stop jogging now.
    Halt,
    Action(PadAction),
}
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct StickAxis {
    pub index: usize,
    pub invert: bool,
}
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct JogMapping {
    pub x: Option<StickAxis>,
    pub y: Option<StickAxis>,
    pub z: Option<StickAxis>,
    /// Must be held for any motion.
    pub dead_man: usize,
    /// Reduces the speed to `slow_factor` while held.
    pub slow: Option<usize>,
    pub slow_factor: f64,
    /// Stick travel without effect, 0..0.9.
    pub dead_zone: f64,
    /// 1 is linear; higher values give finer control near the middle.
    pub curve: f64,
    /// mm/s at full stick.
    pub max_speed: f64,
    pub max_speed_z: f64,
    /// Actions on button press. `Stop` and `Pause` work without the dead-man button.
    pub actions: Vec<(usize, PadAction)>,
}
impl Default for JogMapping {
    fn default() -> Self {
        Self {
            x: Some(StickAxis { index: 0, invert: false }),
            y: Some(StickAxis { index: 1, invert: false }),
            z: None,
            dead_man: 4,
            slow: Some(5),
            slow_factor: 0.1,
            dead_zone: 0.15,
            curve: 2.0,
            max_speed: 50.0,
            max_speed_z: 5.0,
            actions: vec![(1, PadAction::Stop)],
        }
    }
}
impl JogMapping {
    pub fn validate(&self) -> Result<()> {
        let speed = |v: f64| v.is_finite() && v > 0.0;
        if !(0.0..=0.9).contains(&self.dead_zone)
            || !(1.0..=5.0).contains(&self.curve)
            || !(self.slow_factor > 0.0 && self.slow_factor <= 1.0)
            || !speed(self.max_speed)
            || !speed(self.max_speed_z)
        {
            return invalid("dead zone 0 to 0.9, curve 1 to 5, slow factor up to 1 and speeds above zero are required");
        }
        if self.slow == Some(self.dead_man) || self.actions.iter().any(|a| a.0 == self.dead_man) {
            return invalid("the dead-man button cannot have a second function");
        }
        Ok(())
    }
    /// Intents for the change from `before` to `now`. Call it for every report of the controller.
    pub fn map(&self, before: &PadState, now: &PadState) -> Vec<JogIntent> {
        let mut out = vec![];
        let down = |s: &PadState, b: usize| s.connected && s.buttons.get(b).copied().unwrap_or(false);
        let armed = down(now, self.dead_man);
        for &(b, a) in &self.actions {
            if down(now, b) && !down(before, b) && (armed || matches!(a, PadAction::Stop | PadAction::Pause)) {
                out.push(JogIntent::Action(a));
            }
        }
        let was = self.velocity(before);
        let is = if out.contains(&JogIntent::Action(PadAction::Stop)) { None } else { self.velocity(now) };
        match (was, is) {
            (_, Some(v)) if was != is => out.push(JogIntent::Move { x: v[0], y: v[1], z: v[2] }),
            (Some(_), None) => out.push(JogIntent::Halt),
            _ => {}
        }
        out
    }
    /// Requested speeds, or `None` for standing still.
    fn velocity(&self, s: &PadState) -> Option<[f64; 3]> {
        let held = |b: usize| s.buttons.get(b).copied().unwrap_or(false);
        if !s.connected || !held(self.dead_man) || self.actions.iter().any(|(b, a)| *a == PadAction::Stop && held(*b)) {
            return None;
        }
        let read = |a: Option<StickAxis>| {
            let v = a.and_then(|a| s.axes.get(a.index).map(|v| if a.invert { -v } else { *v })).unwrap_or(0.0);
            // Controllers can report nonsense when their battery runs out.
            if v.is_finite() { v.clamp(-1.0, 1.0) } else { 0.0 }
        };
        let shape = |v: f64| if v <= self.dead_zone { 0.0 } else { ((v - self.dead_zone) / (1.0 - self.dead_zone)).powf(self.curve) };
        let k = if self.slow.is_some_and(held) { self.slow_factor } else { 1.0 };
        let (x, y, z) = (read(self.x), read(self.y), read(self.z));
        // The dead zone is round, so that diagonal moves start as easily as straight ones.
        let r = x.hypot(y);
        let xy = shape(r.min(1.0)) * self.max_speed * k / r.max(1e-12);
        let v = [x * xy, y * xy, shape(z.abs()) * z.signum() * self.max_speed_z * k];
        v.iter().any(|v| *v != 0.0).then_some(v)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn pad(x: f64, y: f64, held: &[usize]) -> PadState {
        PadState { axes: vec![x, y], buttons: (0..8).map(|b| held.contains(&b)).collect(), connected: true }
    }
    #[test]
    fn motion_needs_the_dead_man_button() {
        let m = JogMapping::default();
        m.validate().unwrap();
        let idle = pad(0.0, 0.0, &[]);
        assert!(m.map(&idle, &pad(1.0, 0.0, &[])).is_empty());
        let go = pad(1.0, 0.0, &[4]);
        assert_eq!(m.map(&idle, &go), [JogIntent::Move { x: 50.0, y: 0.0, z: 0.0 }]);
        assert!(m.map(&go, &go).is_empty());
        // Letting go, centring, unplugging and Stop all halt.
        assert_eq!(m.map(&go, &pad(1.0, 0.0, &[])), [JogIntent::Halt]);
        assert_eq!(m.map(&go, &pad(0.1, 0.05, &[4])), [JogIntent::Halt]);
        assert_eq!(m.map(&go, &PadState { connected: false, ..go.clone() }), [JogIntent::Halt]);
        assert_eq!(m.map(&go, &pad(1.0, 0.0, &[4, 1])), [JogIntent::Action(PadAction::Stop), JogIntent::Halt]);
        assert!(m.map(&idle, &pad(f64::NAN, f64::INFINITY, &[4])).is_empty());
    }
    #[test]
    fn speed_shape() {
        let m = JogMapping { actions: vec![(2, PadAction::Home), (3, PadAction::Pause)], ..Default::default() };
        let idle = pad(0.0, 0.0, &[]);
        let speed = |s: &PadState| match m.map(&idle, s)[..] {
            [JogIntent::Move { x, y, .. }] => x.hypot(y),
            _ => 0.0,
        };
        assert!((speed(&pad(1.0, 1.0, &[4])) - 50.0).abs() < 1e-9);
        assert!((speed(&pad(0.575, 0.0, &[4])) - 12.5).abs() < 1e-9);
        assert!((speed(&pad(0.0, -1.0, &[4, 5])) - 5.0).abs() < 1e-9);
        assert_eq!(speed(&pad(0.15, 0.0, &[4])), 0.0);
        // Homing needs the dead-man button, pausing does not.
        assert!(m.map(&idle, &pad(0.0, 0.0, &[2])).is_empty());
        assert_eq!(m.map(&idle, &pad(0.0, 0.0, &[2, 4])), [JogIntent::Action(PadAction::Home)]);
        assert_eq!(m.map(&idle, &pad(0.0, 0.0, &[3])), [JogIntent::Action(PadAction::Pause)]);
        assert!(JogMapping { slow: Some(4), ..Default::default() }.validate().is_err());
    }
}
