//! Translation access for the user interface. `tr(key, english)` keeps the English text next to
//! its key; `tools/extract` style tests make sure the catalogs contain every key.
use std::borrow::Cow;
use std::sync::RwLock;
use std::sync::atomic::{AtomicBool, Ordering};

type Lookup = Box<dyn Fn(&str) -> Option<String> + Send + Sync>;
static LOOKUP: RwLock<Option<Lookup>> = RwLock::new(None);

static RTL: AtomicBool = AtomicBool::new(false);
/// Whether the language is written from right to left, so that the window is mirrored.
pub fn rtl() -> bool {
    RTL.load(Ordering::Relaxed)
}
pub fn set_rtl(on: bool) {
    RTL.store(on, Ordering::Relaxed);
}
/// A row that begins at the side where reading begins.
pub fn row() -> eframe::egui::Layout {
    use eframe::egui::{Align, Layout};
    if rtl() { Layout::right_to_left(Align::Center) } else { Layout::left_to_right(Align::Center) }
}
/// A row that begins at the opposite side.
pub fn row_end() -> eframe::egui::Layout {
    use eframe::egui::{Align, Layout};
    if rtl() { Layout::left_to_right(Align::Center) } else { Layout::right_to_left(Align::Center) }
}
pub fn install(f: Option<Lookup>) {
    if let Ok(mut l) = LOOKUP.write() {
        *l = f;
    }
}
pub fn tr(key: &str, english: &'static str) -> Cow<'static, str> {
    LOOKUP.read().ok().and_then(|l| l.as_ref().and_then(|f| f(key))).map_or(Cow::Borrowed(english), Cow::Owned)
}
/// Puts the words of a line in the order in which they are seen. egui shapes each word of a script written
/// from right to left correctly, but always places words from left to right.
pub fn visual(text: &str) -> String {
    use unicode_bidi::{BidiClass, BidiInfo, bidi_class};
    let b = BidiInfo::new(text, None);
    let mut out = String::with_capacity(text.len());
    for p in &b.paragraphs {
        let (levels, runs) = b.visual_runs(p, p.range.clone());
        for r in runs {
            if !levels[r.start].is_rtl() {
                out += &text[r];
                continue;
            }
            // Letters of a word stay together for the shaper; signs between words are single pieces.
            let mut pieces: Vec<String> = vec![];
            let mut in_word = false;
            for c in text[r].chars() {
                let letter = matches!(bidi_class(c), BidiClass::R | BidiClass::AL | BidiClass::NSM);
                match pieces.last_mut() {
                    Some(w) if letter && in_word => w.push(c),
                    _ => pieces.push(if letter { c } else { mirrored(c) }.into()),
                }
                in_word = letter;
            }
            out.extend(pieces.into_iter().rev());
        }
    }
    out
}
fn mirrored(c: char) -> char {
    match c {
        '(' => ')',
        ')' => '(',
        '[' => ']',
        ']' => '[',
        '<' => '>',
        '>' => '<',
        '«' => '»',
        '»' => '«',
        c => c,
    }
}
#[cfg(test)]
mod tests {
    #[test]
    fn words_are_placed_from_right_to_left() {
        use super::visual;
        assert_eq!(visual("Save as…"), "Save as…");
        assert_eq!(
            visual("\u{5e9}\u{5de}\u{5d9}\u{5e8}\u{5d4} \u{5d1}\u{5e9}\u{5dd}…"),
            "…\u{5d1}\u{5e9}\u{5dd} \u{5e9}\u{5de}\u{5d9}\u{5e8}\u{5d4}"
        );
        assert_eq!(
            visual("\u{5e9}\u{5de}\u{5d9}\u{5e8}\u{5d4} (\u{5d0}\u{5d1}\u{5d2}) SVG 12 \u{5e7}\u{5d5}\u{5d1}\u{5e5}"),
            "\u{5e7}\u{5d5}\u{5d1}\u{5e5} SVG 12 (\u{5d0}\u{5d1}\u{5d2}) \u{5e9}\u{5de}\u{5d9}\u{5e8}\u{5d4}"
        );
    }
}
