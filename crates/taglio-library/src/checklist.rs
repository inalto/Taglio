//! Pre-job checklist and project notes.
use crate::Time;
use taglio_document::{ChecklistItem, Project};

/// Ticks for one job. Live state: it is never stored with the project.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct Checklist {
    items: Vec<(ChecklistItem, bool)>,
}
impl Checklist {
    pub fn new(items: &[ChecklistItem]) -> Self {
        Self { items: items.iter().map(|i| (i.clone(), false)).collect() }
    }
    pub fn items(&self) -> impl Iterator<Item = (&ChecklistItem, bool)> {
        self.items.iter().map(|(i, t)| (i, *t))
    }
    /// `false` when there is no such item.
    pub fn tick(&mut self, index: usize, ticked: bool) -> bool {
        self.items.get_mut(index).map(|i| i.1 = ticked).is_some()
    }
    /// Required items that still have to be ticked.
    pub fn open(&self) -> Vec<&str> {
        self.items.iter().filter(|(i, t)| i.required && !t).map(|(i, _)| i.text.as_str()).collect()
    }
    /// The job may start.
    pub fn is_ready(&self) -> bool {
        self.open().is_empty()
    }
    /// After a job: everything has to be checked again.
    pub fn reset(&mut self) {
        self.items.iter_mut().for_each(|i| i.1 = false);
    }
    /// Follow an edited list. Only items that did not change at all stay ticked.
    pub fn sync(&mut self, items: &[ChecklistItem]) {
        let mut old = std::mem::take(&mut self.items);
        self.items = items
            .iter()
            .map(|i| match old.iter().position(|(o, _)| o == i) {
                Some(k) => old.remove(k),
                None => (i.clone(), false),
            })
            .collect();
    }
}
/// One item per line; a leading `!` makes it required. Empty lines are skipped.
pub fn parse_items(text: &str) -> Vec<ChecklistItem> {
    let item = |l: &str| {
        let (text, required) = l.trim().strip_prefix('!').map_or((l.trim(), false), |t| (t.trim(), true));
        (!text.is_empty()).then(|| ChecklistItem { text: text.into(), required })
    };
    text.lines().filter_map(item).collect()
}
/// The reverse of [`parse_items`].
pub fn format_items(items: &[ChecklistItem]) -> String {
    items.iter().map(|i| format!("{}{}\n", if i.required { "! " } else { "" }, i.text)).collect()
}
/// Notes to show right after opening the project.
pub fn notes_on_open(p: &Project) -> Option<&str> {
    (p.show_notes_on_open && !p.notes.trim().is_empty()).then_some(p.notes.as_str())
}
/// Adds a dated paragraph. `now` is written as given, in UTC.
pub fn append_note(notes: &mut String, text: &str, now: Time) {
    let text = text.trim();
    if text.is_empty() {
        return;
    }
    notes.truncate(notes.trim_end().len());
    if !notes.is_empty() {
        notes.push_str("\n\n");
    }
    notes.push_str(&format!("[{}] {text}\n", now.format("%Y-%m-%d %H:%M UTC")));
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn required_items_block_the_start() {
        assert!(Checklist::default().is_ready());
        let items = parse_items("! Extraction on\n\nLens clean\n!  Goggles \n!\n");
        assert_eq!(items.len(), 3);
        assert_eq!(parse_items(&format_items(&items)), items);
        let mut c = Checklist::new(&items);
        c.tick(1, true);
        assert_eq!(c.open(), ["Extraction on", "Goggles"]);
        assert!(c.tick(0, true) && c.tick(2, true) && !c.tick(9, true));
        assert!(c.is_ready());
        let mut edited = items.clone();
        edited[2].text = "Goggles 445 nm".into();
        c.sync(&edited);
        assert_eq!(c.open(), ["Goggles 445 nm"]);
        assert_eq!(c.items().filter(|i| i.1).count(), 2);
        c.reset();
        assert_eq!(c.open().len(), 2);
    }
    #[test]
    fn notes() {
        let mut p = Project::new(1., 1.);
        let t = chrono::DateTime::from_timestamp(0, 0).unwrap();
        append_note(&mut p.notes, " first ", t);
        append_note(&mut p.notes, "", t);
        append_note(&mut p.notes, "second", t);
        assert_eq!(p.notes, "[1970-01-01 00:00 UTC] first\n\n[1970-01-01 00:00 UTC] second\n");
        assert!(notes_on_open(&p).is_none());
        p.show_notes_on_open = true;
        assert!(notes_on_open(&p).is_some());
    }
}
