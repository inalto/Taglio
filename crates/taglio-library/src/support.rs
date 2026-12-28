//! Support archive: everything is redacted, shown first, and only approved entries are written.
//!
//! Redaction finds known patterns. It cannot recognise every private detail (a customer's name in
//! a file name, for example), which is why the preview shows the exact content of every entry.
use crate::store::{Previous, write_atomic};
use crate::{LibraryError, Result, Time, zipio};
use regex::{Captures, Regex};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::collections::{BTreeMap, BTreeSet};
use std::net::Ipv6Addr;
use std::path::Path;

/// Collected by the caller. Empty fields are fine.
#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct SystemInfo {
    pub app_version: String,
    pub os: String,
    pub os_version: String,
    pub arch: String,
    pub cpu: String,
    pub memory_mb: u64,
    pub graphics: String,
    pub locale: String,
    pub display_scale: f64,
}
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
pub enum RedactionKind {
    HomeFolder,
    UserName,
    HostName,
    Email,
    IpAddress,
    MacAddress,
    Credentials,
    SerialNumber,
}
/// What is known about the user's computer. Unknown fields may stay empty: the general patterns
/// still apply.
#[derive(Debug, Clone, Default)]
pub struct Identity {
    pub user: String,
    pub home: String,
    pub host: String,
}
impl Identity {
    pub fn from_env() -> Self {
        let var = |names: &[&str]| names.iter().find_map(|n| std::env::var(n).ok().filter(|v| !v.is_empty())).unwrap_or_default();
        Self { user: var(&["USERNAME", "USER", "LOGNAME"]), home: var(&["USERPROFILE", "HOME"]), host: var(&["COMPUTERNAME", "HOSTNAME"]) }
    }
}
type Counts = BTreeMap<RedactionKind, usize>;

/// Replaces private details in text and JSON.
pub struct Redactor {
    rules: Vec<(RedactionKind, Regex, &'static str)>,
    names: Vec<(RedactionKind, Regex, &'static str)>,
    ipv6: Regex,
}
/// JSON fields whose value is always removed.
const SECRET_FIELDS: &[&str] =
    &["password", "passwd", "passphrase", "token", "secret", "apikey", "privatekey", "credential", "cookie", "authorization"];

impl Redactor {
    pub fn new(id: &Identity) -> Result<Self> {
        use RedactionKind::*;
        let re = |s: &str| Regex::new(s).map_err(|e| LibraryError::Invalid(format!("redaction pattern: {e}")));
        let mut names = vec![];
        // Paths appear with either slash, and doubled backslashes inside JSON.
        let home = id.home.trim_end_matches(['/', '\\']);
        if home.len() > 3 {
            let parts: Vec<_> = home.split(['/', '\\']).map(regex::escape).collect();
            names.push((HomeFolder, re(&format!("(?i){}", parts.join(r"[\\/]+")))?, "<home>"));
        }
        names.push((HomeFolder, re(r#"(?i)(?:\b[a-z]:)?[\\/]+(?:users|home)[\\/]+[^\\/\r\n"'<>|:*?,;]+"#)?, "<home>"));
        for (kind, name, with) in [(UserName, &id.user, "<user>"), (HostName, &id.host, "<host>")] {
            let n = name.trim();
            if n.is_empty() {
                continue;
            }
            let e = regex::escape(n);
            // Short names are part of many words; longer ones are replaced everywhere.
            let edge = |c: Option<char>| if n.chars().count() < 4 && c.is_some_and(|c| c.is_alphanumeric()) { r"\b" } else { "" };
            names.push((kind, re(&format!("(?i){}{e}{}", edge(n.chars().next()), edge(n.chars().last())))?, with));
        }
        let rules = vec![
            (Credentials, re(r"(?i)\b([a-z][a-z0-9+.-]*://)[^\s/@]+@")?, "$1<credentials>@"),
            (Credentials, re(r"(?s)-----BEGIN [A-Z ]*PRIVATE KEY-----.*?(?:-----END [A-Z ]*PRIVATE KEY-----|\z)")?, "<private key>"),
            (Credentials, re(r"(?i)\b(bearer|basic)\s+[a-z0-9._~+/=-]{8,}")?, "$1 <secret>"),
            (
                Credentials,
                re(
                    r#"(?i)([\w-]*(?:password|passwd|passphrase|pwd|token|secret|api[_-]?key|private[_-]?key|authorization|cookie)\\?["']?\s*[:=]\s*)(?:\\?"[^"]*"|'[^']*'|[^\s&,;"'}]+)"#,
                )?,
                "$1<secret>",
            ),
            (Email, re(r"(?i)[a-z0-9._%+-]+@[a-z0-9-]+(?:\.[a-z0-9-]+)+")?, "<email>"),
            (MacAddress, re(r"(?i)\b[0-9a-f]{2}(?:[:-][0-9a-f]{2}){5}\b")?, "<mac>"),
            (IpAddress, re(r"\b(?:(?:25[0-5]|2[0-4]\d|1?\d?\d)\.){3}(?:25[0-5]|2[0-4]\d|1?\d?\d)\b")?, "<ip>"),
            (
                SerialNumber,
                re(
                    r#"(?i)(\b(?:serial[ _-]?(?:number|no\.?|nr\.?|#)|serial\\?["']?\s*[:=]|s/n|sn[:=#])\\?["']?\s*[:=#]?\s*)\\?["']?[a-z0-9][a-z0-9_./-]{2,}\\?["']?"#,
                )?,
                "$1<serial>",
            ),
            // Keys and tokens without a name: long runs of letters and digits.
            (
                Credentials,
                re(
                    r"\b(?:eyJ[A-Za-z0-9_-]+\.[A-Za-z0-9_-]+\.[A-Za-z0-9_-]+|[A-Fa-f0-9]{32,}|(?:sk|pk|ghp|gho|xox[bp])[_-][A-Za-z0-9_-]{16,})",
                )?,
                "<secret>",
            ),
        ];
        Ok(Self { rules, names, ipv6: re(r"[0-9A-Fa-f:.]*:[0-9A-Fa-f:.]*:[0-9A-Fa-f:.]*")? })
    }
    pub fn text(&self, s: &str) -> (String, Counts) {
        let mut counts = Counts::new();
        let out = self.run(s, &mut counts);
        (out, counts)
    }
    fn run(&self, s: &str, counts: &mut Counts) -> String {
        let mut out = s.to_owned();
        // Credentials first: a user name inside them must not break their pattern.
        for (kind, re, with) in self.rules.iter().take(4).chain(&self.names).chain(self.rules.iter().skip(4)) {
            let n = re.find_iter(&out).count();
            if n > 0 {
                *counts.entry(kind.clone()).or_default() += n;
                out = re.replace_all(&out, *with).into_owned();
            }
        }
        let text = out.clone();
        let mut n = 0;
        out = self
            .ipv6
            .replace_all(&text, |c: &Captures<'_>| {
                let Some(m) = c.get(0) else { return String::new() };
                // `std::fmt` contains the valid address `d::f`: it must stand alone.
                let alone = |ch: Option<char>| ch.is_none_or(|c| !(c.is_alphanumeric() || c == '_'));
                let t = m.as_str().trim_end_matches('.');
                let free = alone(text[..m.start()].chars().next_back()) && alone(text[m.end()..].chars().next());
                if free && t.len() > 2 && t.parse::<Ipv6Addr>().is_ok() {
                    n += 1;
                    format!("<ip>{}", &m.as_str()[t.len()..])
                } else {
                    m.as_str().to_owned()
                }
            })
            .into_owned();
        if n > 0 {
            *counts.entry(RedactionKind::IpAddress).or_default() += n;
        }
        out
    }
    /// Secret fields lose their value; all other keys and strings are treated as text.
    pub fn json(&self, v: &Value) -> (Value, Counts) {
        let mut counts = Counts::new();
        let out = self.value(v, &mut counts);
        (out, counts)
    }
    fn value(&self, v: &Value, n: &mut Counts) -> Value {
        match v {
            Value::String(s) => self.run(s, n).into(),
            Value::Array(a) => a.iter().map(|v| self.value(v, n)).collect(),
            Value::Object(o) => {
                let mut out = serde_json::Map::new();
                for (k, v) in o {
                    let plain: String = k.chars().filter(|c| c.is_alphanumeric()).collect::<String>().to_lowercase();
                    let scalar = v.is_string() || v.is_number();
                    let v = if !v.is_null() && !v.is_boolean() && SECRET_FIELDS.iter().any(|f| plain.contains(f)) {
                        *n.entry(RedactionKind::Credentials).or_default() += 1;
                        "<secret>".into()
                    } else if scalar && matches!(plain.as_str(), "serial" | "serialnumber" | "serialno" | "sn") {
                        *n.entry(RedactionKind::SerialNumber).or_default() += 1;
                        "<serial>".into()
                    } else {
                        self.value(v, n)
                    };
                    out.insert(self.run(k, n), v);
                }
                out.into()
            }
            _ => v.clone(),
        }
    }
}

/// One file of the archive exactly as it would be written.
#[derive(Debug, Clone, PartialEq)]
pub struct SupportEntry {
    pub name: String,
    pub content: String,
    /// How many details were replaced, by kind.
    pub redactions: Counts,
}
#[derive(Debug, Clone, PartialEq, Default)]
pub struct SupportPreview {
    pub entries: Vec<SupportEntry>,
}
#[derive(Debug, Serialize, Deserialize)]
pub struct SupportManifest {
    pub created: Time,
    pub included: Vec<ManifestEntry>,
    /// Entries the user left out.
    pub excluded: Vec<String>,
    pub note: String,
}
#[derive(Debug, Serialize, Deserialize)]
pub struct ManifestEntry {
    pub name: String,
    pub bytes: usize,
    pub redactions: Counts,
}
impl SupportPreview {
    /// `logs` are pairs of name and text; the names become `logs/<name>`.
    pub fn build(redactor: &Redactor, system: &SystemInfo, settings: Option<&Value>, logs: &[(String, String)]) -> Result<Self> {
        let mut entries = vec![];
        let pretty =
            |v: &Value| serde_json::to_string_pretty(v).map_err(|e| LibraryError::Invalid(format!("cannot show the settings: {e}")));
        let system = serde_json::to_value(system).map_err(|e| LibraryError::Invalid(format!("cannot show the system information: {e}")))?;
        for (name, v) in [("system.json", Some(&system)), ("settings.json", settings)] {
            let Some(v) = v else { continue };
            let (v, redactions) = redactor.json(v);
            entries.push(SupportEntry { name: name.into(), content: pretty(&v)?, redactions });
        }
        let mut used = BTreeSet::new();
        for (name, text) in logs {
            let (content, redactions) = redactor.text(text);
            let clean: String =
                redactor.text(name).0.chars().map(|c| if c.is_alphanumeric() || "._-".contains(c) { c } else { '_' }).collect();
            let name = crate::materials::free_name(&clean, |n| used.contains(n));
            used.insert(name.clone());
            entries.push(SupportEntry { name: format!("logs/{name}"), content, redactions });
        }
        Ok(Self { entries })
    }
    /// Writes the approved entries and a manifest that also lists what was left out.
    pub fn write(&self, path: &Path, approved: &BTreeSet<String>, now: Time) -> Result<SupportManifest> {
        if let Some(n) = approved.iter().find(|a| !self.entries.iter().any(|e| e.name == **a)) {
            return Err(LibraryError::NotFound(format!("the entry '{n}'")));
        }
        let (yes, no): (Vec<_>, Vec<_>) = self.entries.iter().partition(|e| approved.contains(&e.name));
        if yes.is_empty() {
            return Err(LibraryError::Invalid("select at least one entry for the support archive".into()));
        }
        let m = SupportManifest {
            created: now,
            included: yes
                .iter()
                .map(|e| ManifestEntry { name: e.name.clone(), bytes: e.content.len(), redactions: e.redactions.clone() })
                .collect(),
            excluded: no.iter().map(|e| e.name.clone()).collect(),
            note: "Known patterns of private data were replaced automatically and the user approved every entry.".into(),
        };
        let json = serde_json::to_vec_pretty(&m).map_err(|e| LibraryError::Invalid(format!("cannot write the manifest: {e}")))?;
        let files = yes.iter().map(|e| (e.name.clone(), e.content.as_bytes()));
        write_atomic(path, &zipio::pack(std::iter::once(("manifest.json".to_owned(), &json[..])).chain(files))?, Previous::Discard)?;
        Ok(m)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn redactor() -> Redactor {
        Redactor::new(&Identity { user: "mrossi".into(), home: r"C:\Users\mrossi".into(), host: "LASER-PC".into() }).unwrap()
    }
    #[test]
    fn private_details_disappear() {
        let secret = [
            (r"open C:\Users\mrossi\Desktop\a.svg", "mrossi"),
            (r#"{"p":"C:\\Users\\mrossi\\a"}"#, "mrossi"),
            ("open c:/users/MRossi/a.svg", "Rossi"),
            ("/home/giulia/x.svg", "giulia"),
            ("/Users/giulia/x.svg", "giulia"),
            ("on laser-pc now", "laser-pc"),
            ("mail mario.rossi+x@studio-laser.example.it ok", "studio"),
            ("connect 192.168.1.20:8080", "192.168"),
            ("connect [fe80::1ff:fe23:4567:890a]:80", "fe80"),
            ("at 2001:db8::1.", "2001"),
            ("mac 00:1A:2b:3c:4d:5e", "3c"),
            ("http://admin:hunter2@laser.local/x", "hunter2"),
            ("http://admin@laser.local/x", "admin"),
            ("password=hunter2 x", "hunter2"),
            (r#""wifi_password": "hunter two""#, "hunter"),
            ("GET /?api_key=abcdef&x=1", "abcdef"),
            ("Authorization: Bearer abcdefghijk.lmn", "abcdefg"),
            ("access_token: 'xyz 1'", "xyz"),
            ("id 0123456789abcdef0123456789abcdef", "0123"),
            ("jwt eyJhbGci.eyJzdWIi.c2ln", "eyJ"),
            ("serial number: AB-12345", "12345"),
            ("S/N XK9921", "9921"),
            (r#""serial": "XK9921""#, "9921"),
            ("-----BEGIN PRIVATE KEY-----\nMIIE\n-----END PRIVATE KEY-----", "MIIE"),
            ("token=mrossi123", "123"),
        ];
        let r = redactor();
        for (text, private) in secret {
            let (out, n) = r.text(text);
            assert!(!out.to_lowercase().contains(&private.to_lowercase()), "{text} -> {out}");
            assert!(!n.is_empty());
        }
    }
    #[test]
    fn useful_text_stays() {
        let r = redactor();
        for t in [
            "taglio 1.2.3 started at 12:30:45.123",
            "error in std::fmt::Display",
            "Serial port COM3 opened at 115200 baud",
            "G1 X10.5 Y-3 S500 F6000",
            "planned 1234 moves :: done",
            "$110=6000.000",
        ] {
            assert_eq!(r.text(t).0, t);
        }
    }
    #[test]
    fn short_user_names_only_match_words() {
        let r = Redactor::new(&Identity { user: "al".into(), ..Default::default() }).unwrap();
        assert_eq!(r.text("al saw a signal").0, "<user> saw a signal");
        assert_eq!(Redactor::new(&Identity::default()).unwrap().text("plain").0, "plain");
    }
    #[test]
    fn json_fields() {
        let v = serde_json::json!({"Password": "x", "auth": {"apiKey": 5}, "token": null, "serial": 77, "connection": {"Serial": {"port": "COM3"}},
            "list": ["me@example.org", 3], "mrossi": true, "tokens_enabled": true});
        let (out, n) = redactor().json(&v);
        assert_eq!(
            out,
            serde_json::json!({"Password": "<secret>", "auth": {"apiKey": "<secret>"}, "token": null, "serial": "<serial>",
            "connection": {"Serial": {"port": "COM3"}}, "list": ["<email>", 3], "<user>": true, "tokens_enabled": true})
        );
        assert_eq!(n[&RedactionKind::Credentials], 2);
    }
    #[test]
    fn only_approved_entries_are_written() {
        let logs = [("today.log".to_owned(), "from 10.0.0.7".to_owned()), ("../mrossi/evil".to_owned(), "b".to_owned())];
        let p = SupportPreview::build(
            &redactor(),
            &SystemInfo { os: "linux".into(), ..Default::default() },
            Some(&serde_json::json!({"a": 1})),
            &logs,
        )
        .unwrap();
        let names: Vec<_> = p.entries.iter().map(|e| e.name.as_str()).collect();
        assert_eq!(names, ["system.json", "settings.json", "logs/today.log", "logs/.._mrossi_evil".replace("mrossi", "_user_").as_str()]);
        assert_eq!(p.entries[2].content, "from <ip>");
        let d = tempfile::tempdir().unwrap();
        let f = d.path().join("s.zip");
        let now = chrono::DateTime::from_timestamp(0, 0).unwrap();
        assert!(p.write(&f, &BTreeSet::new(), now).is_err());
        assert!(p.write(&f, &["nope".to_owned()].into(), now).is_err());
        assert!(!f.exists());
        p.write(&f, &["logs/today.log".to_owned()].into(), now).unwrap();
        let z = zipio::unpack(&std::fs::read(&f).unwrap(), "t").unwrap();
        assert_eq!(z.keys().collect::<Vec<_>>(), ["logs/today.log", "manifest.json"]);
        assert_eq!(z["logs/today.log"], b"from <ip>");
        let m: SupportManifest = serde_json::from_slice(&z["manifest.json"]).unwrap();
        assert_eq!((m.included.len(), m.excluded.len()), (1, 3));
    }
}
