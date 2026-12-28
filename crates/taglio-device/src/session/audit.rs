//! Record of everything that was done to the machine.
use chrono::{DateTime, Utc};
use serde::Serialize;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
pub enum AuditKind {
    Connection,
    State,
    Command,
    Job,
    Safety,
    Error,
}
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct AuditEntry {
    pub time: DateTime<Utc>,
    pub kind: AuditKind,
    /// Starts with `SIMULATOR` if no real machine was involved.
    pub detail: String,
}
/// Hides passwords and keys: the value after `password`, `pwd`, `token`, `key`, `secret` or `pass`,
/// ESP3D-style `[ESP...]` arguments, and credentials in URLs.
pub fn redact(s: &str) -> String {
    let mut out = s.to_owned();
    if let Some(i) = out.find("://")
        && let Some(at) = out[i + 3..].find('@').filter(|at| !out[i + 3..i + 3 + at].contains(['/', ' ']))
    {
        out.replace_range(i + 3..i + 3 + at, "***");
    }
    // ASCII lower case keeps byte positions.
    let low = out.to_ascii_lowercase();
    if low.trim_start().starts_with("[esp") {
        let end = out.find(']').map_or(out.len(), |i| i + 1);
        return format!("{} ***", &out[..end]);
    }
    for k in ["password", "passwd", "pwd", "secret", "token", "apikey", "api_key", "pass"] {
        if let Some(i) = low.find(k)
            && let Some(eq) = low[i..].find(['=', ':'])
            && low[i..i + eq].len() <= k.len() + 2
        {
            out.truncate(i + eq + 1);
            out.push_str("***");
            break;
        }
    }
    out
}
#[cfg(test)]
mod tests {
    use super::redact;
    #[test]
    fn hides_secrets() {
        assert_eq!(redact("$Sta/Password=hunter2"), "$Sta/Password=***");
        assert_eq!(redact("[ESP401]P=1 T=S V=abc"), "[ESP401] ***");
        assert_eq!(redact("http://me:pw@host/x"), "http://***@host/x");
        assert_eq!(redact("G1 X1 S5"), "G1 X1 S5");
    }
}
