//! Keyboard shortcuts: command ids to key chords, with conflicts and user overrides.
//!
//! Text form: modifiers and one key joined by `+`, for example `Mod+Shift+K`, `F5`, `Alt+Plus`.
//! `Mod` is Cmd on macOS and Ctrl elsewhere, so one table fits all systems.
use crate::store::{self, Loaded, Stored};
use crate::{LibraryError, Result};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::fmt;
use std::path::Path;
use std::str::FromStr;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Platform {
    Mac,
    Other,
}
impl Platform {
    pub const fn current() -> Self {
        if cfg!(target_os = "macos") { Self::Mac } else { Self::Other }
    }
}
/// Named keys in their canonical spelling, followed by accepted aliases.
const NAMED: &[&[&str]] = &[
    &["Space"],
    &["Enter", "Return"],
    &["Escape", "Esc"],
    &["Tab"],
    &["Backspace"],
    &["Delete", "Del"],
    &["Insert", "Ins"],
    &["Home"],
    &["End"],
    &["PageUp", "PgUp"],
    &["PageDown", "PgDn"],
    &["Up", "ArrowUp"],
    &["Down", "ArrowDown"],
    &["Left", "ArrowLeft"],
    &["Right", "ArrowRight"],
    &["Plus"],
    &["Num0"],
    &["Num1"],
    &["Num2"],
    &["Num3"],
    &["Num4"],
    &["Num5"],
    &["Num6"],
    &["Num7"],
    &["Num8"],
    &["Num9"],
    &["NumAdd"],
    &["NumSubtract"],
    &["NumMultiply"],
    &["NumDivide"],
    &["NumDecimal"],
    &["NumEnter"],
];
/// Canonical key name: one upper-case character, `F1` to `F24` or a named key.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct Key(String);
impl Key {
    pub fn name(&self) -> &str {
        &self.0
    }
}
impl FromStr for Key {
    type Err = LibraryError;
    fn from_str(s: &str) -> Result<Self> {
        let mut c = s.chars();
        if let (Some(ch), None) = (c.next(), c.next()) {
            if ch == '+' {
                return Ok(Self("Plus".into()));
            }
            if ch.is_whitespace() || ch.is_control() {
                return Err(LibraryError::Invalid("a shortcut needs a visible key; write 'Space' for the space bar".into()));
            }
            let mut up = ch.to_uppercase();
            // Characters such as 'ß' have no single upper-case form.
            let one = up.next().filter(|_| up.next().is_none()).unwrap_or(ch);
            return Ok(Self(one.to_string()));
        }
        if let Some(n) = s.strip_prefix(['F', 'f']).and_then(|n| n.parse::<u8>().ok()).filter(|n| (1..=24).contains(n)) {
            return Ok(Self(format!("F{n}")));
        }
        let named = NAMED.iter().find(|n| n.iter().any(|a| a.eq_ignore_ascii_case(s)));
        named.map(|n| Self(n[0].into())).ok_or_else(|| LibraryError::Invalid(format!("'{s}' is not a known key")))
    }
}
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct Chord {
    /// Cmd on macOS, Ctrl elsewhere.
    pub primary: bool,
    pub ctrl: bool,
    pub alt: bool,
    pub shift: bool,
    /// Cmd on macOS, the Windows/Super key elsewhere.
    pub meta: bool,
    pub key: Key,
}
impl Chord {
    pub fn new(key: Key) -> Self {
        Self { primary: false, ctrl: false, alt: false, shift: false, meta: false, key }
    }
    /// Physical form: `Mod` replaced by the real modifier. Two chords clash when these are equal.
    pub fn physical(&self, p: Platform) -> Self {
        let mut c = self.clone();
        if std::mem::take(&mut c.primary) {
            match p {
                Platform::Mac => c.meta = true,
                Platform::Other => c.ctrl = true,
            }
        }
        c
    }
    /// Label for menus: `Ctrl+Shift+K`, or `⇧⌘K` on macOS.
    pub fn label(&self, p: Platform) -> String {
        let c = self.physical(p);
        if p == Platform::Other {
            return c.to_string();
        }
        let mods = [(c.ctrl, '⌃'), (c.alt, '⌥'), (c.shift, '⇧'), (c.meta, '⌘')];
        let key = if c.key.0 == "Plus" { "+" } else { &c.key.0 };
        mods.iter().filter(|m| m.0).map(|m| m.1).chain(key.chars()).collect()
    }
}
impl fmt::Display for Chord {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        for (on, name) in [(self.primary, "Mod"), (self.ctrl, "Ctrl"), (self.alt, "Alt"), (self.shift, "Shift"), (self.meta, "Meta")] {
            if on {
                write!(f, "{name}+")?;
            }
        }
        f.write_str(&self.key.0)
    }
}
impl FromStr for Chord {
    type Err = LibraryError;
    fn from_str(s: &str) -> Result<Self> {
        let s = s.trim();
        // The key itself may be a plus sign: "Ctrl++".
        let (mods, key) = match s.strip_suffix('+') {
            Some("") => ("", "+"),
            Some(rest) => match rest.strip_suffix('+') {
                Some(mods) if !mods.is_empty() => (mods, "+"),
                _ => return Err(LibraryError::Invalid(format!("'{s}' ends without a key"))),
            },
            None => match s.rsplit_once('+') {
                Some(("", _)) => return Err(LibraryError::Invalid(format!("'{s}' starts without a modifier"))),
                Some(x) => x,
                None => ("", s),
            },
        };
        let mut c = Self::new(key.trim().parse()?);
        for m in mods.split('+').map(str::trim).filter(|_| !mods.is_empty()) {
            let flag = match m.to_ascii_lowercase().as_str() {
                "mod" | "primary" => &mut c.primary,
                "ctrl" | "control" => &mut c.ctrl,
                "alt" | "option" => &mut c.alt,
                "shift" => &mut c.shift,
                "meta" | "cmd" | "command" | "super" | "win" => &mut c.meta,
                _ => return Err(LibraryError::Invalid(format!("'{m}' in '{s}' is not a modifier key"))),
            };
            if std::mem::replace(flag, true) {
                return Err(LibraryError::Invalid(format!("'{m}' occurs twice in '{s}'")));
            }
        }
        Ok(c)
    }
}
impl Serialize for Chord {
    fn serialize<S: serde::Serializer>(&self, s: S) -> std::result::Result<S::Ok, S::Error> {
        s.collect_str(self)
    }
}
impl<'de> Deserialize<'de> for Chord {
    fn deserialize<D: serde::Deserializer<'de>>(d: D) -> std::result::Result<Self, D::Error> {
        String::deserialize(d)?.parse().map_err(serde::de::Error::custom)
    }
}

/// A command the user interface offers.
#[derive(Debug, Clone, PartialEq)]
pub struct Command {
    pub id: String,
    /// Translated name, used by the search only.
    pub label: String,
    /// Commands of different scopes may share a chord; the empty scope is active everywhere.
    pub scope: String,
    pub defaults: Vec<Chord>,
}
impl Command {
    /// An invalid default chord is an error.
    pub fn new(id: &str, label: &str, scope: &str, defaults: &[&str]) -> Result<Self> {
        let defaults = defaults.iter().map(|c| c.parse()).collect::<Result<_>>()?;
        Ok(Self { id: id.into(), label: label.into(), scope: scope.into(), defaults })
    }
}
/// The file: only what differs from the defaults. An empty list switches a command's keys off.
#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
#[serde(transparent)]
pub struct Overrides(pub BTreeMap<String, Vec<Chord>>);
impl Stored for Overrides {
    const FORMAT: &'static str = "taglio-hotkeys";
    const VERSION: u32 = 1;
}
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct KeyConflict {
    pub chord: Chord,
    /// At least two command ids.
    pub commands: Vec<String>,
}
#[derive(Debug, Clone, PartialEq)]
pub struct Hotkeys {
    commands: Vec<Command>,
    overrides: Overrides,
    pub platform: Platform,
}
impl Hotkeys {
    pub fn new(commands: Vec<Command>, platform: Platform) -> Self {
        Self { commands, overrides: Overrides::default(), platform }
    }
    pub fn commands(&self) -> &[Command] {
        &self.commands
    }
    /// Entries of unknown commands are kept: they may belong to another version.
    pub fn overrides(&self) -> &Overrides {
        &self.overrides
    }
    /// Returns the ids this version does not know.
    pub fn set_overrides(&mut self, o: Overrides) -> Vec<String> {
        self.overrides = o;
        self.overrides.0.keys().filter(|k| self.command(k).is_err()).cloned().collect()
    }
    fn command(&self, id: &str) -> Result<&Command> {
        self.commands.iter().find(|c| c.id == id).ok_or_else(|| LibraryError::NotFound(format!("the command '{id}'")))
    }
    pub fn chords(&self, id: &str) -> &[Chord] {
        match (self.overrides.0.get(id), self.command(id)) {
            (Some(v), _) => v,
            (None, Ok(c)) => &c.defaults,
            _ => &[],
        }
    }
    pub fn is_changed(&self, id: &str) -> bool {
        self.overrides.0.contains_key(id)
    }
    /// The command for a pressed chord; one of `scope` wins over a global one.
    pub fn lookup(&self, pressed: &Chord, scope: &str) -> Option<&str> {
        let p = pressed.physical(self.platform);
        let hit = |s: &str| {
            let mut c = self.commands.iter().filter(|c| c.scope == s);
            c.find(|c| self.chords(&c.id).iter().any(|x| x.physical(self.platform) == p)).map(|c| c.id.as_str())
        };
        hit(scope).or_else(|| hit(""))
    }
    /// Other commands that already react to `chord` when `id` is active.
    pub fn users_of(&self, chord: &Chord, id: &str) -> Vec<&str> {
        let Ok(me) = self.command(id) else { return vec![] };
        let p = chord.physical(self.platform);
        let meets = |c: &&Command| c.id != id && (c.scope == me.scope || c.scope.is_empty() || me.scope.is_empty());
        let uses = |c: &&Command| self.chords(&c.id).iter().any(|x| x.physical(self.platform) == p);
        self.commands.iter().filter(meets).filter(uses).map(|c| c.id.as_str()).collect()
    }
    /// All clashes, ordered by chord.
    pub fn conflicts(&self) -> Vec<KeyConflict> {
        let mut m: BTreeMap<Chord, Vec<String>> = BTreeMap::new();
        for c in &self.commands {
            for k in self.chords(&c.id) {
                if !self.users_of(k, &c.id).is_empty() {
                    let v = m.entry(k.physical(self.platform)).or_default();
                    if !v.contains(&c.id) {
                        v.push(c.id.clone());
                    }
                }
            }
        }
        m.into_iter().map(|(chord, commands)| KeyConflict { chord, commands }).collect()
    }
    /// Fails without changing anything when another command uses one of the chords.
    pub fn set(&mut self, id: &str, chords: Vec<Chord>) -> Result<()> {
        self.command(id)?;
        for c in &chords {
            if let Some(other) = self.users_of(c, id).first() {
                return Err(LibraryError::Duplicate(format!("the shortcut {} for '{other}'", c.label(self.platform))));
            }
        }
        self.store(id, chords);
        Ok(())
    }
    /// Takes the chords away from the commands that use them now and returns their ids.
    pub fn set_forced(&mut self, id: &str, chords: Vec<Chord>) -> Result<Vec<String>> {
        self.command(id)?;
        let mut robbed = vec![];
        for c in &chords {
            let users: Vec<String> = self.users_of(c, id).into_iter().map(Into::into).collect();
            let p = c.physical(self.platform);
            for u in users {
                let left = self.chords(&u).iter().filter(|x| x.physical(self.platform) != p).cloned().collect();
                self.store(&u, left);
                robbed.push(u);
            }
        }
        self.store(id, chords);
        Ok(robbed)
    }
    fn store(&mut self, id: &str, mut chords: Vec<Chord>) {
        let mut seen = std::collections::BTreeSet::new();
        chords.retain(|c| seen.insert(c.physical(self.platform)));
        if self.command(id).is_ok_and(|c| c.defaults == chords) {
            self.overrides.0.remove(id);
        } else {
            self.overrides.0.insert(id.into(), chords);
        }
    }
    /// No keys for this command.
    pub fn clear(&mut self, id: &str) -> Result<()> {
        self.set(id, vec![])
    }
    /// Back to the default. A user of the same chord shows up in [`Hotkeys::conflicts`].
    pub fn reset(&mut self, id: &str) {
        self.overrides.0.remove(id);
    }
    pub fn reset_all(&mut self) {
        self.overrides.0.clear();
    }
    /// Every word must occur in the id, the label or a chord as written or shown.
    pub fn search(&self, query: &str) -> Vec<&Command> {
        let words: Vec<String> = query.split_whitespace().map(str::to_lowercase).collect();
        let fits = |c: &&Command| {
            let keys: String = self.chords(&c.id).iter().map(|k| format!(" {k} {}", k.label(self.platform))).collect();
            let text = format!("{} {}{keys}", c.id, c.label).to_lowercase();
            words.iter().all(|w| text.contains(w))
        };
        self.commands.iter().filter(fits).collect()
    }
    pub fn save(&self, path: &Path) -> Result<()> {
        store::save(path, &self.overrides)
    }
    /// Reads and applies a file. Warnings include unknown commands and clashes.
    pub fn load(&mut self, path: &Path) -> Result<Vec<String>> {
        let Some(Loaded { value, mut warnings }) = store::load::<Overrides>(path)? else { return Ok(vec![]) };
        warnings.extend(self.set_overrides(value).into_iter().map(|u| format!("the shortcut of the unknown command '{u}' is ignored")));
        warnings.extend(self.conflicts().iter().map(|c| format!("{} is used by {}", c.chord.label(self.platform), c.commands.join(", "))));
        Ok(warnings)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use proptest::prelude::*;
    fn c(s: &str) -> Chord {
        s.parse().unwrap()
    }
    fn keys(p: Platform) -> Hotkeys {
        let cmd = |id, scope, d: &[&str]| Command::new(id, &format!("The {id} command"), scope, d).unwrap();
        Hotkeys::new(
            vec![
                cmd("save", "", &["Mod+S"]),
                cmd("open", "", &["Mod+O", "F3"]),
                cmd("node-delete", "nodes", &["Delete"]),
                cmd("text-end", "text", &["Delete"]),
            ],
            p,
        )
    }
    #[test]
    fn parsing() {
        assert_eq!(c("ctrl + SHIFT+k").to_string(), "Ctrl+Shift+K");
        assert_eq!(c("Ctrl++"), c("Ctrl+Plus"));
        assert_eq!(c("+").to_string(), "Plus");
        assert_eq!(c("cmd+esc").to_string(), "Meta+Escape");
        assert_eq!(c("è").to_string(), "È");
        assert_eq!(c("f12").to_string(), "F12");
        for bad in ["", "+K", "++", "Ctrl+", "Ctrl", "Foo+K", "Ctrl+Ctrl+K", "F25", "F0", "Mod+Nope", "Ctrl+ ", "Ctrl+++"] {
            assert!(bad.parse::<Chord>().is_err(), "{bad:?} was accepted");
        }
        assert!(Command::new("x", "x", "", &["Hyper+K"]).is_err());
    }
    #[test]
    fn labels() {
        assert_eq!(c("Mod+Shift+K").label(Platform::Other), "Ctrl+Shift+K");
        assert_eq!(c("Mod+Shift+Plus").label(Platform::Mac), "⇧⌘+");
    }
    #[test]
    fn mod_clashes_depend_on_the_platform() {
        assert_eq!(keys(Platform::Other).users_of(&c("Ctrl+S"), "open"), ["save"]);
        assert!(keys(Platform::Mac).users_of(&c("Ctrl+S"), "open").is_empty());
        assert_eq!(keys(Platform::Mac).users_of(&c("Cmd+S"), "open"), ["save"]);
    }
    #[test]
    fn set_clear_reset() {
        let mut k = keys(Platform::Other);
        assert!(k.conflicts().is_empty(), "different scopes may share a key");
        assert!(k.set("open", vec![c("Mod+S")]).is_err() && !k.is_changed("open"));
        assert_eq!(k.set_forced("open", vec![c("Ctrl+S"), c("Mod+S")]).unwrap(), ["save"]);
        assert_eq!((k.chords("open").len(), k.chords("save").len()), (1, 0));
        assert_eq!(k.lookup(&c("Ctrl+S"), "nodes"), Some("open"));
        k.reset("save");
        assert_eq!(k.conflicts(), [KeyConflict { chord: c("Ctrl+S"), commands: vec!["save".into(), "open".into()] }]);
        k.clear("open").unwrap();
        assert!(k.conflicts().is_empty() && k.is_changed("open"));
        k.set("open", vec![c("Mod+O"), c("F3")]).unwrap();
        assert!(!k.is_changed("open"), "the default is not stored");
        assert!(k.set("nope", vec![]).is_err());
        assert_eq!(k.lookup(&c("Delete"), "text"), Some("text-end"));
        assert_eq!(k.lookup(&c("Delete"), ""), None);
        // A global command clashes with every scope.
        assert_eq!(k.users_of(&c("Delete"), "save").len(), 2);
    }
    #[test]
    fn search_and_file() {
        let mut k = keys(Platform::Other);
        assert_eq!(k.search("ctrl+s")[0].id, "save");
        assert_eq!(k.search("the DELETE").len(), 2);
        k.set("save", vec![c("F2")]).unwrap();
        let d = tempfile::tempdir().unwrap();
        let f = d.path().join("h.json");
        k.save(&f).unwrap();
        let mut o = keys(Platform::Other);
        assert!(o.load(&f).unwrap().is_empty());
        assert_eq!(o, k);
        std::fs::write(&f, r#"{"format":"taglio-hotkeys","version":1,"data":{"gone":["F9"],"save":["F3"]}}"#).unwrap();
        assert_eq!(o.load(&f).unwrap().len(), 2);
        o.reset_all();
        assert_eq!(o, keys(Platform::Other));
        std::fs::write(&f, r#"{"format":"taglio-hotkeys","version":1,"data":{"save":["Hyper+F3"]}}"#).unwrap();
        std::fs::remove_file(store::sibling(&f, "bak")).ok();
        assert!(o.load(&f).is_err());
    }
    proptest! {
        #[test]
        fn text_round_trip(primary: bool, ctrl: bool, alt: bool, shift: bool, meta: bool, k in prop_oneof![
            "[a-zA-Z0-9!-/:-~]", "F([1-9]|1[0-9]|2[0-4])", "\\PC", prop::sample::select(NAMED.iter().map(|n| n[0].to_owned()).collect::<Vec<_>>())
        ]) {
            if let Ok(key) = k.parse::<Key>() {
                let c = Chord { primary, ctrl, alt, shift, meta, key };
                prop_assert_eq!(c.to_string().parse::<Chord>().unwrap(), c.clone());
                prop_assert_eq!(c.to_string().to_lowercase().parse::<Chord>().map(|c| c.shift).unwrap_or(shift), shift);
                let json = serde_json::to_string(&c).unwrap();
                prop_assert_eq!(serde_json::from_str::<Chord>(&json).unwrap(), c);
            }
        }
        #[test]
        fn parser_never_panics(s in "\\PC{0,20}") {
            if let Ok(c) = s.parse::<Chord>() {
                prop_assert_eq!(c.to_string().parse::<Chord>().unwrap(), c);
            }
        }
        #[test]
        fn parser_survives_near_misses(s in "(Ctrl|Shift|Mod|[+ ]|K|F1|Plus){0,6}") {
            if let Ok(c) = s.parse::<Chord>() {
                prop_assert_eq!(c.to_string().parse::<Chord>().unwrap(), c);
            }
        }
    }
}
