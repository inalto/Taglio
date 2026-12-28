//! Translations for messages that come from the planner, the rotary and the check before a start.
//!
//! Those crates write complete English sentences. `localize` recognises the sentence and fills the
//! translated one; anything unknown stays in English.
use crate::i18n::tr;

const fn msg(key: &'static str, english: &'static str) -> (&'static str, &'static str) {
    (key, english)
}
/// `%1`, `%2`, … stand for names and numbers.
const MESSAGES: &[(&str, &str)] = &[
    msg("msg-empty-selection", "Only the selection is to be output, but nothing is selected"),
    msg("msg-empty-selection-fix", "Select artwork or turn off \"selected only\""),
    msg("msg-unassigned", "'%1' has no operation and will not be output"),
    msg("msg-unassigned-fix", "Assign it to an operation"),
    msg("msg-unresolved-fix", "Correct the shape's properties"),
    msg("msg-image-in-vector", "Image '%1' is in '%2', which has no image layer; it will not be output"),
    msg("msg-image-in-vector-fix", "Set the operation to Image"),
    msg("msg-vector-in-image", "'%1' is in '%2', which only outputs images"),
    msg("msg-vector-in-image-fix", "Convert it to an image or change the operation"),
    msg("msg-open-fill", "'%1' has %2 open path(s), which cannot be filled"),
    msg("msg-open-fill-fix", "Close or join the paths"),
    msg("msg-grayscale", "'%1': %2 cannot change power within a line"),
    msg("msg-grayscale-fix", "Choose a dithering method"),
    msg("msg-missing-image", "The file for '%1' is missing"),
    msg("msg-missing-image-fix", "Relink the image"),
    msg("msg-image-failed-fix", "Reduce the resolution or replace the image"),
    msg("msg-out-of-bounds", "Artwork lies outside the machine's working area"),
    msg("msg-out-of-bounds-fix", "Move or resize the artwork, or change the job origin"),
    msg("msg-travel-bounds", "Overscan or lead moves leave the working area"),
    msg("msg-travel-bounds-fix", "Move the artwork away from the edge or reduce the overscan"),
    msg("msg-origin-unknown", "The laser position is unknown, so the working area could not be checked"),
    msg("msg-origin-unknown-fix", "Connect and home the machine, or frame the job before starting"),
    msg("msg-empty", "There is nothing to output"),
    msg("msg-empty-fix", "Assign visible artwork to an enabled operation"),
    msg("msg-settings-fix", "Correct the operation settings"),
    msg("msg-speed-limit", "%1: %2 mm/s is above the machine limit of %3 mm/s"),
    msg("msg-speed-limit-fix", "The controller will run slower than planned; lower the speed"),
    msg("msg-unsupported-setting", "%1: %2 is not supported by %3 and stays inactive"),
    msg("msg-unsupported-setting-fix", "Remove the setting or choose a device that supports it"),
    msg("msg-kerf-open", "'%1': kerf is not applied to open paths"),
    msg("msg-kerf-open-fix", "Close the paths if they need compensation"),
    msg("msg-kerf-lost", "'%1': kerf compensation removed details smaller than the kerf"),
    msg("msg-kerf-lost-fix", "Check the preview or reduce the kerf"),
    msg("msg-not-ready", "the machine is not ready (%1)"),
    msg("msg-busy", "the machine is busy (%1)"),
    msg("msg-checklist", "the checklist is not complete"),
    msg("msg-plan-errors", "the plan has errors"),
    msg("msg-other-plan", "the output was made from another plan"),
    msg("msg-stale-plan", "the design changed after planning; plan again"),
    msg("msg-other-device", "the output was made for other device settings; plan again"),
    msg("msg-session-device", "the connection uses other device settings; connect again"),
    msg("msg-damaged", "the output is damaged"),
    msg("msg-origin-shifted", "a user origin shifts the machine coordinates; clear it first"),
    msg("msg-no-origin", "no user origin is set"),
    msg("msg-no-position", "the current laser position is not known"),
    msg("msg-leaves-area", "the job leaves the machine area from this origin"),
    msg("msg-power-scale", "the controller uses %1 for full power ($30), the device settings %2"),
    msg("msg-laser-mode-off", "laser mode ($32) is switched off in the controller"),
    msg("msg-rot-object", "the object diameter must be greater than zero"),
    msg("msg-rot-object-fix", "Measure the object and enter its diameter"),
    msg("msg-rot-roller", "the roller diameter must be greater than zero"),
    msg("msg-rot-roller-fix", "Measure a roller and enter its diameter"),
    msg("msg-rot-turn", "the distance per turn must be greater than zero"),
    msg("msg-rot-turn-fix", "Use the rotary calibration to find it"),
    msg("msg-rot-second", "the second diameter must be greater than zero"),
    msg("msg-rot-second-fix", "Enter the diameter at the other end or switch taper off"),
    msg("msg-rot-slice", "the slice width must be greater than zero"),
    msg("msg-rot-slice-fix", "Enter a width such as 1 mm or switch slicing off"),
    msg("msg-rot-axis", "toolpaths carry only X and Y, so the rotary must replace one of them"),
    msg("msg-rot-axis-fix", "Choose X or Y as rotary axis and connect the rotary there"),
    msg("msg-rot-wrap", "the artwork is %1 mm long but the object measures only %2 mm around; %3 mm will be marked over the beginning"),
    msg("msg-rot-wrap-fix", "Make the artwork shorter or check the object diameter"),
    msg("msg-rot-wide", "a slice covers more than a quarter turn, so its edges are far out of focus"),
    msg("msg-rot-wide-fix", "Use narrower slices"),
    msg("msg-rot-wander", "tapered objects wander sideways on rollers"),
    msg("msg-rot-wander-fix", "Use a chuck, or support the object so that it cannot move"),
    msg("msg-op-speed", "speed must be greater than zero"),
    msg("msg-op-min", "minimum power must be 0-100 %"),
    msg("msg-op-max", "maximum power must be 0-100 %"),
    msg("msg-op-min-max", "minimum power is above maximum power"),
    msg("msg-op-passes", "passes must be 1-1000"),
    msg("msg-op-interval", "line interval must be at least 0.005 mm"),
    msg("msg-op-overscan", "overscan cannot be negative"),
    msg("msg-op-kerf", "kerf must be within 10 mm"),
    msg("msg-op-overcut", "overcut cannot be negative"),
    msg("msg-op-pierce", "pierce time cannot be negative"),
    msg("msg-op-z", "Z values must be numbers"),
    msg("msg-op-tab", "tab width must be greater than zero"),
    msg("msg-op-tab-power", "tab power must be 0-100 %"),
    msg("msg-op-perforation", "perforation length must be greater than zero"),
    msg("msg-op-tab-spacing", "tab spacing must exceed the tab width"),
    msg("msg-op-lead-in", "lead-in length must be greater than zero"),
    msg("msg-op-lead-out", "lead-out length must be greater than zero"),
];
/// Literal text before, between and after the placeholders, and their numbers.
fn split(t: &str) -> (Vec<&str>, Vec<usize>) {
    let (mut literals, mut numbers, mut from) = (vec![], vec![], 0);
    for (i, _) in t.match_indices('%') {
        if let Some(n) = t[i + 1..].chars().next().and_then(|c| c.to_digit(10)).filter(|n| *n > 0) {
            literals.push(&t[from..i]);
            numbers.push(n as usize);
            from = i + 2;
        }
    }
    literals.push(&t[from..]);
    (literals, numbers)
}
/// The texts standing in for the placeholders, which appear in ascending order in `english`.
fn captures<'a>(english: &str, text: &'a str) -> Option<Vec<&'a str>> {
    let (literals, _) = split(english);
    let mut text = text.strip_prefix(literals[0])?;
    let mut out = Vec::new();
    for literal in &literals[1..] {
        let end = if literal.is_empty() { text.len() } else { text.find(literal)? };
        out.push(&text[..end]);
        text = &text[end + literal.len()..];
    }
    text.is_empty().then_some(out)
}
pub fn localize(text: &str) -> String {
    for (key, english) in MESSAGES {
        if let Some(c) = captures(english, text) {
            let t = tr(key, english);
            let (literals, numbers) = split(&t);
            let mut out = literals[0].to_owned();
            for (n, literal) in numbers.iter().zip(&literals[1..]) {
                out += c.get(n - 1).copied().unwrap_or("?");
                out += literal;
            }
            return out;
        }
    }
    // "Name: problem"
    match text.split_once(": ") {
        Some((name, rest)) => format!("{name}: {}", localize(rest)),
        None => text.to_owned(),
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn known_messages_are_recognised() {
        assert_eq!(
            captures("%1: %2 mm/s is above the machine limit of %3 mm/s", "Cut: 500 mm/s is above the machine limit of 200 mm/s"),
            Some(vec!["Cut", "500", "200"])
        );
        assert_eq!(captures("the plan has errors", "the plan has errors!"), None);
        assert_eq!(localize("'a%b' has no operation and will not be output"), "'a%b' has no operation and will not be output");
        assert!(captures("tab power must be 0-100 %", "tab power must be 0-100 %").is_some());
        assert_eq!(localize("Cut: tab power must be 0-100 %"), "Cut: tab power must be 0-100 %");
        assert_eq!(localize("something else 100%"), "something else 100%");
    }
}
