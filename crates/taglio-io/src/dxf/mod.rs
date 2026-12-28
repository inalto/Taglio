//! DXF. The reader is Taglio's own: it works directly on the group codes so that unusual or
//! damaged files still give what they contain, with a warning for everything left out.
mod read;
mod tags;
mod text;
mod write;

use crate::build::Rgb;
use crate::*;

pub struct Dxf;
impl Translator for Dxf {
    fn info(&self) -> FormatInfo {
        FormatInfo {
            id: "dxf",
            name: "DXF",
            extensions: &["dxf"],
            read: Support::Partial("2D drawings in text or binary form; hatches, points and 3D objects are left out"),
            write: Support::Partial("AutoCAD 2004 text format; images are left out"),
            geometry: "lines, arcs and cubic splines are exact; other splines within the tolerance",
            text: "read as editable text without inline formatting; written as paths",
            images: "none",
            colors: "layers with index or true colours become operations and back",
            units: "$INSUNITS is honoured; written in millimetres",
        }
    }
    fn detect(&self, b: &[u8]) -> Match {
        if b.starts_with(tags::BINARY) || is_dwg(b) {
            return Match::Sure;
        }
        let head = String::from_utf8_lossy(&b[..b.len().min(4096)]).into_owned();
        let mut l = head.trim_start_matches('\u{feff}').lines().map(str::trim);
        loop {
            match (l.next(), l.next()) {
                (Some("999"), Some(_)) => {}
                (Some("0"), Some("SECTION")) => return Match::Sure,
                _ => return Match::No,
            }
        }
    }
    fn import(&self, bytes: &[u8], o: &ImportOptions, progress: &mut Progress<'_>) -> Result<Imported> {
        if is_dwg(bytes) {
            return Err(IoError::Unsupported {
                format: "reading DWG".into(),
                reason: "it is a binary AutoCAD drawing. Save it as DXF and import that file".into(),
            });
        }
        read::import(bytes, o, progress)
    }
    fn export(&self, p: &Project, r: &Resolver<'_>, o: &ExportOptions, progress: &mut Progress<'_>) -> Result<Exported> {
        write::export(p, r, o, progress)
    }
}
fn is_dwg(b: &[u8]) -> bool {
    b.len() > 6 && b.starts_with(b"AC1") && b[3..6].iter().all(u8::is_ascii_digit)
}

/// Colour of an AutoCAD colour index 1..=255. Index 7 is black here: it means "contrast with the
/// background" and drawings are shown on white.
fn aci(i: u8) -> Rgb {
    match i {
        0 | 7 => [0, 0, 0],
        1 => [255, 0, 0],
        2 => [255, 255, 0],
        3 => [0, 255, 0],
        4 => [0, 255, 255],
        5 => [0, 0, 255],
        6 => [255, 0, 255],
        8 => [128; 3],
        9 => [192; 3],
        250.. => [51, 91, 132, 173, 214, 255].map(|v| [v; 3])[i as usize - 250],
        _ => {
            // 24 hues in steps of 15 degrees; five brightness levels, each also half saturated.
            let v = [255.0, 204.0, 153.0, 127.0, 76.0][(i % 10 / 2) as usize];
            let low = if i % 2 == 1 { v / 2.0 } else { 0.0 };
            let h = (i / 10 - 1) as f64 / 4.0;
            [0.0, 4.0, 2.0].map(|o| {
                let k = ((h + o) % 6.0 - 3.0).abs() - 1.0;
                (low + (v - low) * k.clamp(0.0, 1.0)) as u8
            })
        }
    }
}
fn nearest_aci(c: Rgb) -> u8 {
    let d = |i: u8| aci(i).iter().zip(c).map(|(a, b)| (*a as i32 - b as i32).pow(2)).sum::<i32>();
    (1..=255).min_by_key(|&i| d(i)).unwrap_or(7)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn index_colors() {
        assert_eq!(
            [10, 11, 14, 50, 90, 130, 170, 210].map(aci),
            [[255, 0, 0], [255, 127, 127], [153, 0, 0], [255, 255, 0], [0, 255, 0], [0, 255, 255], [0, 0, 255], [255, 0, 255]]
        );
        assert_eq!([[255, 0, 0], [0, 0, 0], [250, 250, 5]].map(nearest_aci), [1, 7, 2]);
    }
}
