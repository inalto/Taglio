//! G-code profiles and the streaming encoder.
mod encode;
mod profile;
pub(crate) mod template;

pub use encode::*;
pub use profile::*;
pub use template::{Template, TemplateDiagnostic, Value, Var};
