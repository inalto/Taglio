//! Time source passed in from outside, so that tests and the simulator run on virtual time.
use chrono::{DateTime, Utc};
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, Instant};

pub trait Clock: Send + Sync {
    /// Time since an arbitrary start; never goes backwards.
    fn elapsed(&self) -> Duration;
    /// Calendar time for audit records.
    fn now(&self) -> DateTime<Utc>;
    fn is_virtual(&self) -> bool {
        false
    }
}
pub struct SystemClock(Instant);
impl SystemClock {
    pub fn new() -> Self {
        Self(Instant::now())
    }
}
impl Default for SystemClock {
    fn default() -> Self {
        Self::new()
    }
}
impl Clock for SystemClock {
    fn elapsed(&self) -> Duration {
        self.0.elapsed()
    }
    fn now(&self) -> DateTime<Utc> {
        Utc::now()
    }
}
/// Advances only when told to. Clones share the same time.
#[derive(Clone, Default)]
pub struct VirtualClock(Arc<AtomicU64>);
impl VirtualClock {
    pub fn new() -> Self {
        Self::default()
    }
    pub fn advance(&self, d: Duration) {
        self.0.fetch_add(d.as_nanos() as u64, Ordering::SeqCst);
    }
}
impl Clock for VirtualClock {
    fn elapsed(&self) -> Duration {
        Duration::from_nanos(self.0.load(Ordering::SeqCst))
    }
    fn now(&self) -> DateTime<Utc> {
        DateTime::<Utc>::UNIX_EPOCH + chrono::Duration::nanoseconds(self.0.load(Ordering::SeqCst) as i64)
    }
    fn is_virtual(&self) -> bool {
        true
    }
}
