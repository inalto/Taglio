//! Laser devices: G-code encoding, transports, a simulator and the control session.
//!
//! This crate decides when a beam may switch on. The rules it keeps:
//! - Nothing moves or fires on its own. A job needs a [`session::StartToken`], which only
//!   [`session::confirm_start`] can make.
//! - A lost connection or acknowledgement during a job never counts as completion and never resumes;
//!   the session becomes `Uncertain` until it is reconciled.
//! - No adapter claims to be verified on hardware. Results from the simulator say `SIMULATOR`.
pub mod adapters;
pub mod clock;
pub mod fake;
pub mod gcode;
pub mod lex;
pub mod session;
pub mod sim;
pub mod transport;

pub use taglio_document as document;

/// Marks everything that did not come from a real machine.
pub const SIMULATOR_LABEL: &str = "SIMULATOR";

/// Hash that a plan and a job carry to prove which device settings they were made for.
pub fn device_hash(d: &document::device::DeviceProfile) -> String {
    document::content_hash(d)
}
pub(crate) fn hex_sha256(bytes: &[u8]) -> String {
    use sha2::{Digest, Sha256};
    Sha256::digest(bytes).iter().map(|b| format!("{b:02x}")).collect()
}
