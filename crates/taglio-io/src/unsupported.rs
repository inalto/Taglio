//! Formats Taglio knows about but deliberately refuses, each with a reason.
use crate::*;

pub(crate) fn refuse_write(i: &FormatInfo) -> IoError {
    let reason = match i.write {
        Support::Unsupported(r) => r,
        _ => "this translator only reads",
    };
    IoError::Unsupported { format: format!("writing {}", i.name), reason: reason.into() }
}

struct Refused {
    id: &'static str,
    name: &'static str,
    extensions: &'static [&'static str],
    reason: &'static str,
}
impl Translator for Refused {
    fn info(&self) -> FormatInfo {
        let s = Support::Unsupported(self.reason);
        FormatInfo {
            id: self.id,
            name: self.name,
            extensions: self.extensions,
            read: s,
            write: s,
            geometry: "none",
            text: "none",
            images: "none",
            colors: "none",
            units: "none",
        }
    }
    /// Recognised by extension only.
    fn detect(&self, _: &[u8]) -> Match {
        Match::No
    }
    fn import(&self, _: &[u8], _: &ImportOptions, _: &mut Progress<'_>) -> Result<Imported> {
        Err(IoError::Unsupported { format: format!("reading {}", self.name), reason: self.reason.into() })
    }
    fn export(&self, _: &Project, _: &Resolver<'_>, _: &ExportOptions, _: &mut Progress<'_>) -> Result<Exported> {
        Err(refuse_write(&self.info()))
    }
}
pub(crate) fn all() -> Vec<Box<dyn Translator>> {
    let make = |id, name, extensions, reason| Box::new(Refused { id, name, extensions, reason }) as Box<dyn Translator>;
    vec![
        make(
            "lbrn",
            "LightBurn project",
            &["lbrn", "lbrn2"],
            "it is a proprietary project format without a public specification. Export the artwork as SVG or DXF in the original application and import that file",
        ),
        make(
            "rd",
            "Ruida job (.rd)",
            &["rd"],
            "it is an undocumented machine job, not a drawing. Import the original artwork as SVG, DXF or PDF instead",
        ),
        make(
            "scpro",
            "SCPro project",
            &["scpro"],
            "it is a proprietary project format without a public specification. Export the artwork as SVG or DXF in the original application and import that file",
        ),
        make(
            "eps",
            "PostScript (.eps, .ps)",
            &["eps", "ps"],
            "PostScript programs are not interpreted. Save the artwork as PDF or SVG and import that file",
        ),
    ]
}
