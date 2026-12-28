//! Everything Taglio keeps outside a project: preferences, material and art libraries, hotkeys,
//! translations, backups, bundles, support archives, update checks and the local design bridge.
//!
//! No user interface and no clock: callers pass the current time. Nothing here starts a network
//! request; [`bridge`] listens on the loopback interface only, and only after it was started.
pub mod art;
pub mod bridge;
pub mod bundles;
pub mod checklist;
mod error;
pub mod hotkeys;
pub mod i18n;
pub mod machine_backups;
pub mod materials;
pub mod prefs;
pub mod store;
pub mod support;
pub mod updates;
mod zipio;

pub use error::{LibraryError, Result};
/// The clock type used all over this crate.
pub type Time = chrono::DateTime<chrono::Utc>;
