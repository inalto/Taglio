//! Translations for messages that come from the other crates.
//!
//! Those crates write complete English sentences. `localize` recognises the sentence and fills the
//! translated one; anything unknown stays in English.
use crate::i18n::tr;

const fn msg(key: &'static str, english: &'static str) -> (&'static str, &'static str) {
    (key, english)
}
/// `%1`, `%2`, … stand for names and numbers.
const MESSAGES: &[(&str, &str)] = &[
    msg("msg-update-rejected", "the update information was rejected: %1"),
    msg("msg-update-file", "the downloaded file is not the published one; it was not installed"),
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
    msg("msg-rot-axis", "the A axis cannot be driven, because toolpaths carry only X, Y and Z"),
    msg("msg-rot-axis-fix", "Choose X, Y or Z as rotary axis and connect the rotary there"),
    msg("msg-rot-step", "a rotary on the Z axis turns in steps and needs a step width"),
    msg("msg-rot-step-fix", "Switch on turning in steps and enter a width such as 1 mm"),
    msg("msg-rot-lens", "cylinder correction needs the distance from the scan head to the object"),
    msg("msg-rot-lens-fix", "Measure from the scan head to the top of the object"),
    msg("msg-rot-relative", "a rotary on the Z axis needs absolute coordinates, because the artwork must lie under the middle of the lens"),
    msg("msg-rot-z-offset", "Z offsets cannot be used while the Z axis turns the object; set them to zero"),
    msg("msg-rot-no-z", "the rotary is set to the Z axis, but the device settings have no Z axis"),
    msg("msg-lens-relative", "the lens correction needs absolute coordinates, because it depends on the place in the field"),
    msg("msg-lens-rotary", "the lens correction cannot be used with a rotary in place of X or Y; switch one of them off"),
    msg("msg-lens-outside", "the position X %1 Y %2 lies outside the measured field; move the artwork or measure a larger field"),
    msg("msg-lens-damaged", "the lens correction of this device is damaged; remove it or import it again"),
    msg(
        "msg-lens-order",
        "point %1 is %2 mm away from its place, which is no lens distortion; check the order and the unit of the measurements",
    ),
    msg("msg-lens-fold", "the correction folds over inside the field; check the measurements or use a lower degree"),
    msg("msg-lens-half", "the correction removes less than half of the error; check the measurements or use another method"),
    msg("msg-lens-noise", "hardly more points than unknowns: measuring errors go straight into the correction"),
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
    msg("msg-geo-none", "no intersection found"),
    msg("msg-geo-node", "node not found"),
    msg("msg-geo-empty", "the operation produced no geometry (the distance may be too large)"),
    msg("msg-geo-self", "the path intersects itself; simplify or weld it first"),
    msg("msg-geo-open", "this operation needs closed paths; %1 open path(s) found. Close them first"),
    msg("msg-doc-locked", "'%1' is locked"),
    msg("msg-doc-nothing", "nothing is selected"),
    msg("msg-doc-more", "select at least %1 shapes"),
    msg("msg-doc-no-op", "the operation no longer exists"),
    msg("msg-doc-no-shape", "the shape no longer exists"),
    msg("msg-plan-memory", "%1 needs too much memory (%2 elements). Increase the line interval or split the job"),
    msg("msg-csv-row", "CSV row %1 does not exist; the file has %2 row(s)"),
    msg("msg-csv-read", "cannot read the CSV file: %1"),
    msg("msg-csv-none", "no CSV file is loaded, but the text uses a CSV column"),
    msg("msg-csv-column", "the CSV file has no column '%1' (available: %2)"),
    msg("msg-serial-end", "serial number %1 is past the end of the range (%2)"),
    msg("msg-code-empty", "the barcode has no content"),
    msg("msg-code-char", "%1 cannot encode %2; %3"),
    msg("msg-code-check", "the check digit of this %1 code should be %2, not %3; leave it out to have it calculated"),
    msg("msg-code-long", "%1 cannot hold this content (%2); shorten it or use another code"),
    msg("msg-text-bend", "the bend radius is too small for this text; it must be at least %1 mm"),
    msg("msg-text-font", "the font '%1' cannot be read; it may have been removed or damaged"),
    msg("msg-text-not-font", "this is not a font file, or it is damaged"),
    msg("msg-text-height", "the text height must be a positive number"),
    msg("msg-io-encrypted", "the file is encrypted. Remove the password in the application that created it, then import it again"),
    msg("msg-io-newer", "the file was written by a newer Taglio (file schema %1, this version reads up to %2). Update Taglio to open it"),
    msg("msg-io-invalid", "this is not a valid %1 file: %2"),
    msg("msg-io-unsupported", "%1 is not supported: %2"),
    msg("msg-io-limit", "the file exceeds a safety limit: %1"),
    msg("msg-io-cannot-read", "cannot read '%1': %2"),
    msg("msg-io-cannot-write", "cannot write '%1': %2"),
    msg("msg-io-cannot-open", "cannot open %1: %2"),
    msg("msg-cam-lost", "camera '%1' was not found; refresh the list and check that it is connected"),
    msg("msg-cam-none", "no camera is open; choose one from the list first"),
    msg("msg-cam-late", "the camera did not answer within %1 ms; check the connection or raise the timeout"),
    msg("msg-cam-program", "'%1' could not be found. %2"),
    msg("msg-cam-pattern", "pattern not found: %1"),
    msg("msg-cam-calibration", "calibration failed: %1"),
    msg("msg-cam-alignment", "alignment rejected: %1"),
    msg("msg-feed-late", "the feeder did not finish in time; check its power and connection"),
    msg("msg-feed-empty", "the feeder is empty; load parts"),
    msg("msg-feed-jam", "the feeder is jammed; clear it and check the position of the parts"),
    msg("msg-dev-state", "not possible while the machine is %1"),
    msg("msg-dev-first", "read the machine settings first"),
    msg("msg-dev-profile", "the G-code profile '%1' does not exist"),
    msg("msg-dev-http", "the HTTP request failed: %1"),
    msg("msg-dev-address", "the address '%1' is not valid"),
    msg("msg-dev-sign-in", "the device asks for a user name and a password; enter them in the device settings"),
    msg("msg-dev-url-password", "the address must not contain a password; enter it in its own field"),
    msg("msg-dev-closed", "the connection is not open"),
    msg("msg-dev-lost", "the connection was lost: %1"),
    msg("msg-dev-late", "the device did not take the data in time"),
    msg("msg-dev-text", "the device sent data that is not text or has no line ends"),
    msg("msg-dev-full", "the controller storage is full"),
    msg("msg-dev-no-download", "the controller cannot send stored files back"),
    msg("msg-dev-file-name", "'%1' is not a valid file name"),
    msg("msg-dev-no-file", "there is no file '%1' on the controller"),
    msg("msg-dev-card", "the job on the memory card may still be running; press Stop first"),
    msg("msg-dev-card-old", "the job on the memory card may still be running; press Stop before anything else"),
    msg("msg-dev-card-changed", "the file %1 on the memory card is missing or was changed; upload it again"),
    msg("msg-dev-card-short", "the file %1 on the memory card is not complete; delete it and upload it again"),
    msg("msg-dev-card-broken", "the file %1 on the memory card is incomplete; delete it"),
    msg("msg-dev-card-open", "the controller did not open the file %1; is a memory card inserted?"),
    msg("msg-dev-card-list", "the controller did not list its files; is a memory card inserted?"),
    msg("msg-dev-card-save", "the controller did not confirm that it saved %1"),
    msg("msg-dev-card-delete", "the controller could not delete %1"),
    msg("msg-dev-reports", "the controller reports: %1"),
    msg("msg-dev-cannot-start", "the job cannot start: %1"),
    msg("msg-dev-area", "the movement leaves the machine area"),
    msg("msg-dev-job-area", "the job reaches (%1, %2), outside of the machine area %3 x %4 mm; move or shrink the design"),
    msg("msg-dev-plan-other", "the plan was made for other device settings; plan again"),
    msg("msg-dev-plan-empty", "the plan is empty"),
    msg("msg-dev-permission", "the start permission is no longer valid; check and confirm again"),
    msg("msg-dev-position", "the current position is not known"),
    msg("msg-dev-ended", "the session has ended or does not answer"),
    msg("msg-dev-connection", "%1 cannot be reached over this connection; choose one of: %2"),
    msg("msg-dev-not-supported", "this device does not support %1"),
    msg("msg-dev-by-connection", "%1 is not supported by this connection"),
    msg("msg-lib-exists", "%1 already exists; choose another name"),
    msg("msg-lib-gone", "%1 no longer exists"),
    msg("msg-lib-damaged", "'%1' is damaged: %2"),
    msg("msg-lib-other", "this is a '%1' file, but a '%2' file is needed"),
    msg("msg-any-value", "invalid value: %1"),
    msg("msg-any-unsupported", "not supported: %1"),
    msg("msg-any-file", "this file cannot be used: %1"),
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
                // A cause inside of a message can be a known message as well.
                out += &localize(c.get(n - 1).copied().unwrap_or("?"));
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
