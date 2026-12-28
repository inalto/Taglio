//! Text, variable fields and barcodes turned into geometry.
//!
//! [`TextEngine`] is the [`OutlineProvider`](taglio_document::resolve::OutlineProvider) used by the
//! rest of the application. Everything here is deterministic: the clock comes in through
//! [`VariableContext::now`](taglio_document::resolve::VariableContext).
pub mod barcode;
pub mod fonts;
pub mod shx;
pub mod stroke;
pub mod variables;

pub use barcode::BarcodeError;
pub use fonts::{TextEngine, TextError};
pub use shx::{ShxError, ShxFont};
pub use variables::VariableError;
