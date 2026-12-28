//! Translations for messages that come from the planner and from the check before a start.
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
];
/// The texts standing in for the placeholders, which appear in ascending order in `english`.
fn captures<'a>(english: &str, mut text: &'a str) -> Option<Vec<&'a str>> {
    let mut parts = english.split('%');
    text = text.strip_prefix(parts.next()?)?;
    let mut out = Vec::new();
    for p in parts {
        let literal = p.get(1..)?;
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
            let mut out = String::with_capacity(t.len() + 16);
            let mut parts = t.split('%');
            out += parts.next().unwrap_or_default();
            for p in parts {
                let n = p.chars().next().and_then(|c| c.to_digit(10)).unwrap_or(0) as usize;
                match n.checked_sub(1).and_then(|n| c.get(n)) {
                    Some(v) => {
                        out += v;
                        out += &p[1..];
                    }
                    None => {
                        out.push('%');
                        out += p;
                    }
                }
            }
            return out;
        }
    }
    text.to_owned()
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
        assert_eq!(localize("something else 100%"), "something else 100%");
    }
}
