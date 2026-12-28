//! Colour spaces, converted to RGB without colour management.
use crate::build::Rgb;
use lopdf::{Dictionary, Document, Object};

#[derive(Debug, Clone)]
pub(super) enum Space {
    Gray,
    Rgb,
    Cmyk,
    Lab,
    Indexed {
        base: Box<Space>,
        table: Vec<u8>,
    },
    /// Separation and DeviceN with their tint function.
    Tint {
        inks: usize,
        alternate: Box<Space>,
        function: Option<Function>,
    },
    Pattern,
}
#[derive(Debug, Clone)]
pub(super) enum Function {
    Exponential { c0: Vec<f64>, c1: Vec<f64>, n: f64 },
    Sampled { size: usize, outputs: usize, samples: Vec<f64> },
    Stitched { parts: Vec<Function>, bounds: Vec<f64>, encode: Vec<f64> },
}
fn floats(d: &Dictionary, k: &[u8], doc: &Document) -> Option<Vec<f64>> {
    d.get_deref(k, doc).ok()?.as_array().ok()?.iter().map(|o| doc.dereference(o).ok()?.1.as_float_f64().ok()).collect()
}
impl Function {
    fn parse(o: &Object, doc: &Document, depth: u32) -> Option<Self> {
        let o = doc.dereference(o).ok()?.1;
        let d = match o {
            Object::Dictionary(d) => d,
            Object::Stream(s) => &s.dict,
            _ => return None,
        };
        match d.get_deref(b"FunctionType", doc).ok()?.as_i64().ok()? {
            0 => {
                let size = *floats(d, b"Size", doc)?.first()? as usize;
                let range = floats(d, b"Range", doc)?;
                let one_input = floats(d, b"Domain", doc)?.len() == 2;
                if !one_input || size == 0 || d.get_deref(b"BitsPerSample", doc).ok()?.as_i64().ok()? != 8 {
                    return None;
                }
                let outputs = range.len() / 2;
                let map = floats(d, b"Decode", doc).filter(|v| v.len() == range.len()).unwrap_or(range);
                let data = o.as_stream().ok()?.get_plain_content_with_limit(1 << 20).ok()?;
                let n = size.checked_mul(outputs)?;
                let samples = data.get(..n)?.iter().enumerate().map(|(i, v)| {
                    let k = i % outputs;
                    map[2 * k] + *v as f64 / 255.0 * (map[2 * k + 1] - map[2 * k])
                });
                Some(Self::Sampled { size, outputs, samples: samples.collect() })
            }
            2 => Some(Self::Exponential {
                c0: floats(d, b"C0", doc).unwrap_or(vec![0.0]),
                c1: floats(d, b"C1", doc).unwrap_or(vec![1.0]),
                n: d.get_deref(b"N", doc).ok()?.as_float_f64().ok()?,
            }),
            3 if depth < 4 => {
                let parts: Option<Vec<_>> =
                    d.get_deref(b"Functions", doc).ok()?.as_array().ok()?.iter().map(|f| Self::parse(f, doc, depth + 1)).collect();
                let (parts, bounds, encode) = (parts?, floats(d, b"Bounds", doc)?, floats(d, b"Encode", doc)?);
                (!parts.is_empty() && bounds.len() + 1 == parts.len() && encode.len() == 2 * parts.len()).then_some(Self::Stitched {
                    parts,
                    bounds,
                    encode,
                })
            }
            _ => None,
        }
    }
    fn eval(&self, x: f64) -> Vec<f64> {
        let x = x.clamp(0.0, 1.0);
        match self {
            Self::Exponential { c0, c1, n } => c0.iter().zip(c1).map(|(a, b)| a + x.powf(*n) * (b - a)).collect(),
            Self::Sampled { size, outputs, samples } => {
                let p = x * (size - 1) as f64;
                let (i, f) = (p.floor() as usize, p.fract());
                let at = |i: usize, k: usize| samples.get(i.min(size - 1) * outputs + k).copied().unwrap_or(0.0);
                (0..*outputs).map(|k| at(i, k) * (1.0 - f) + at(i + 1, k) * f).collect()
            }
            Self::Stitched { parts, bounds, encode } => {
                let i = bounds.iter().filter(|b| x >= **b).count();
                let lo = if i == 0 { 0.0 } else { bounds[i - 1] };
                let hi = bounds.get(i).copied().unwrap_or(1.0);
                let t = if hi > lo { (x - lo) / (hi - lo) } else { 0.0 };
                parts[i].eval(encode[2 * i] + t * (encode[2 * i + 1] - encode[2 * i]))
            }
        }
    }
}
fn byte(v: f64) -> u8 {
    (v.clamp(0.0, 1.0) * 255.0).round() as u8
}
impl Space {
    /// `None` for damaged or unknown definitions.
    pub fn parse(o: &Object, resources: &[&Dictionary], doc: &Document, depth: u32) -> Option<Self> {
        if depth > 6 {
            return None;
        }
        let o = doc.dereference(o).ok()?.1;
        match o {
            Object::Name(n) => match &n[..] {
                b"DeviceGray" | b"CalGray" | b"G" => Some(Self::Gray),
                b"DeviceRGB" | b"CalRGB" | b"RGB" => Some(Self::Rgb),
                b"DeviceCMYK" | b"CMYK" => Some(Self::Cmyk),
                b"Pattern" => Some(Self::Pattern),
                n => {
                    let named = resources.iter().find_map(|r| r.get_deref(b"ColorSpace", doc).ok()?.as_dict().ok()?.get(n).ok())?;
                    // A name that refers to itself ends at the depth limit.
                    Self::parse(named, resources, doc, depth + 1)
                }
            },
            Object::Array(a) => {
                let sub = |i: usize| Self::parse(a.get(i)?, resources, doc, depth + 1);
                match doc.dereference(a.first()?).ok()?.1.as_name().ok()? {
                    b"ICCBased" => {
                        let d = &doc.dereference(a.get(1)?).ok()?.1.as_stream().ok()?.dict;
                        match d.get_deref(b"N", doc).ok()?.as_i64().ok()? {
                            1 => Some(Self::Gray),
                            3 => Some(Self::Rgb),
                            4 => Some(Self::Cmyk),
                            _ => None,
                        }
                    }
                    b"Lab" => Some(Self::Lab),
                    b"Indexed" | b"I" => {
                        let table = match doc.dereference(a.get(3)?).ok()?.1 {
                            Object::String(s, _) => s.clone(),
                            Object::Stream(s) => s.get_plain_content_with_limit(1 << 20).ok()?,
                            _ => return None,
                        };
                        Some(Self::Indexed { base: Box::new(sub(1)?), table })
                    }
                    b"Separation" => {
                        Some(Self::Tint { inks: 1, alternate: Box::new(sub(2)?), function: Function::parse(a.get(3)?, doc, 0) })
                    }
                    b"DeviceN" => {
                        let inks = doc.dereference(a.get(1)?).ok()?.1.as_array().ok()?.len();
                        Some(Self::Tint { inks, alternate: Box::new(sub(2)?), function: Function::parse(a.get(3)?, doc, 0) })
                    }
                    b"Pattern" => Some(Self::Pattern),
                    n => Self::parse(&Object::Name(n.to_vec()), &[], doc, depth + 1),
                }
            }
            _ => None,
        }
    }
    pub fn components(&self) -> usize {
        match self {
            Self::Gray | Self::Indexed { .. } => 1,
            Self::Rgb | Self::Lab => 3,
            Self::Cmyk => 4,
            Self::Tint { inks, .. } => *inks,
            Self::Pattern => 0,
        }
    }
    /// Initial colour of the space.
    pub fn initial(&self) -> Rgb {
        match self {
            Self::Cmyk => [0; 3],
            Self::Tint { inks, .. } => self.rgb(&vec![1.0; *inks]),
            Self::Pattern => [128; 3],
            s => s.rgb(&vec![0.0; s.components()]),
        }
    }
    /// True when the conversion is a guess rather than the documented one.
    pub fn is_rough(&self) -> bool {
        matches!(self, Self::Tint { function: None, .. } | Self::Lab | Self::Pattern)
            || matches!(self, Self::Tint { inks, .. } if *inks > 1)
    }
    /// Default range of the sample values of an image.
    pub fn decode(&self, k: usize, bits: u32) -> (f64, f64) {
        match self {
            Self::Indexed { .. } => (0.0, ((1u32 << bits) - 1) as f64),
            Self::Lab if k == 0 => (0.0, 100.0),
            Self::Lab => (-100.0, 100.0),
            _ => (0.0, 1.0),
        }
    }
    pub fn rgb(&self, v: &[f64]) -> Rgb {
        let g = |i: usize| v.get(i).copied().unwrap_or(0.0).clamp(0.0, 1.0);
        match self {
            Self::Gray => [byte(g(0)); 3],
            Self::Rgb => [g(0), g(1), g(2)].map(byte),
            Self::Cmyk => [g(0), g(1), g(2)].map(|c| byte((1.0 - c) * (1.0 - g(3)))),
            Self::Lab => [byte(v.first().copied().unwrap_or(0.0) / 100.0); 3],
            Self::Indexed { base, table } => {
                let n = base.components();
                let i = v.first().copied().unwrap_or(0.0).max(0.0) as usize;
                let c: Vec<f64> = (0..n).map(|k| table.get(i.saturating_mul(n) + k).map_or(0.0, |b| *b as f64 / 255.0)).collect();
                base.rgb(&c)
            }
            Self::Tint { inks: 1, alternate, function: Some(f) } => alternate.rgb(&f.eval(g(0))),
            // More ink is darker.
            Self::Tint { .. } => [byte(1.0 - v.iter().copied().fold(0.0, f64::max)); 3],
            Self::Pattern => [128; 3],
        }
    }
}
