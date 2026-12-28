//! Signed update information.
//!
//! The caller downloads the manifest and its detached ed25519 signature and shows the result.
//! Nothing is downloaded or installed here. `examples/release.rs` writes and signs manifests.
use crate::{LibraryError, Result, Time};
use serde::{Deserialize, Serialize};
use std::cmp::Ordering;
use std::fmt;
use std::str::FromStr;

/// Version according to semver.org. Build metadata is dropped, since it has no order.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Version {
    pub major: u64,
    pub minor: u64,
    pub patch: u64,
    /// Identifiers of a pre-release such as `beta.2`; empty for a release.
    pub pre: Vec<String>,
}
impl FromStr for Version {
    type Err = LibraryError;
    fn from_str(s: &str) -> Result<Self> {
        let bad = || LibraryError::Invalid(format!("'{s}' is not a version such as 1.2.3 or 1.2.3-beta.1"));
        let digits = |t: &str| !t.is_empty() && t.bytes().all(|b| b.is_ascii_digit());
        let core = s.split_once('+').map_or(s, |x| x.0);
        let (core, pre) = core.split_once('-').map_or((core, None), |(a, b)| (a, Some(b)));
        let n: Vec<u64> = core.split('.').map(|p| if digits(p) { p.parse().ok() } else { None }).collect::<Option<_>>().ok_or_else(bad)?;
        let [major, minor, patch] = n[..] else { return Err(bad()) };
        let pre: Vec<String> = pre.map(|p| p.split('.').map(Into::into).collect()).unwrap_or_default();
        if pre.iter().any(|p| p.is_empty() || !p.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-')) {
            return Err(bad());
        }
        Ok(Self { major, minor, patch, pre })
    }
}
impl fmt::Display for Version {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}.{}.{}", self.major, self.minor, self.patch)?;
        if self.pre.is_empty() { Ok(()) } else { write!(f, "-{}", self.pre.join(".")) }
    }
}
impl Ord for Version {
    fn cmp(&self, o: &Self) -> Ordering {
        let part = |a: &String, b: &String| match (a.parse::<u64>(), b.parse::<u64>()) {
            (Ok(x), Ok(y)) => x.cmp(&y),
            (Ok(_), Err(_)) => Ordering::Less,
            (Err(_), Ok(_)) => Ordering::Greater,
            _ => a.cmp(b),
        };
        let pre = || match (self.pre.is_empty(), o.pre.is_empty()) {
            (true, true) => Ordering::Equal,
            (true, false) => Ordering::Greater,
            (false, true) => Ordering::Less,
            _ => {
                let first = self.pre.iter().zip(&o.pre).map(|(a, b)| part(a, b)).find(|c| c.is_ne());
                first.unwrap_or_else(|| self.pre.len().cmp(&o.pre.len()))
            }
        };
        (self.major, self.minor, self.patch).cmp(&(o.major, o.minor, o.patch)).then_with(pre)
    }
}
impl PartialOrd for Version {
    fn partial_cmp(&self, o: &Self) -> Option<Ordering> {
        Some(self.cmp(o))
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Download {
    /// `windows`, `macos` or `linux`, as in `std::env::consts::OS`.
    pub os: String,
    /// As in `std::env::consts::ARCH`.
    pub arch: String,
    pub url: String,
    pub size: u64,
    pub sha256: String,
}
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Manifest {
    /// Always `taglio-update`, so that another signed file cannot be passed off as a manifest.
    pub format: String,
    pub version: String,
    pub published: Time,
    /// An old manifest replayed by someone in between must not hide newer releases for ever.
    pub expires: Time,
    #[serde(default)]
    pub notes: String,
    #[serde(default)]
    pub notes_url: Option<String>,
    #[serde(default)]
    pub downloads: Vec<Download>,
}
// One short-lived value per check: its size does not matter.
#[allow(clippy::large_enum_variant)]
#[derive(Debug, Clone, PartialEq)]
pub enum UpdateStatus {
    UpToDate,
    /// `download` is `None` when there is nothing for this system.
    Available {
        version: Version,
        published: Time,
        notes: String,
        notes_url: Option<String>,
        download: Option<Download>,
    },
}
fn invalid(m: &str) -> LibraryError {
    LibraryError::Invalid(format!("the update information was rejected: {m}"))
}
/// Reads a key written as 64 hexadecimal digits.
pub fn public_key(text: &str) -> Option<[u8; 32]> {
    let t = text.trim();
    let mut out = [0; 32];
    if t.len() != 64 || !t.is_ascii() {
        return None;
    }
    for (i, o) in out.iter_mut().enumerate() {
        *o = u8::from_str_radix(&t[2 * i..2 * i + 2], 16).ok()?;
    }
    Some(out)
}
/// Accepts the 64 raw bytes or their hexadecimal text.
fn signature(b: &[u8]) -> Option<[u8; 64]> {
    if let Ok(raw) = b.try_into() {
        return Some(raw);
    }
    let t = std::str::from_utf8(b).ok()?.trim();
    let mut out = [0; 64];
    if t.len() != 128 || !t.is_ascii() {
        return None;
    }
    for (i, o) in out.iter_mut().enumerate() {
        *o = u8::from_str_radix(&t[2 * i..2 * i + 2], 16).ok()?;
    }
    Some(out)
}
/// The signature covers the exact bytes of the manifest and is checked before they are parsed.
pub fn verify(manifest: &[u8], sig: &[u8], public_key: &[u8; 32], now: Time) -> Result<Manifest> {
    let key = ed25519_dalek::VerifyingKey::from_bytes(public_key).map_err(|_| invalid("the public key is not valid"))?;
    let sig = signature(sig).ok_or_else(|| invalid("the signature is unreadable"))?;
    key.verify_strict(manifest, &ed25519_dalek::Signature::from_bytes(&sig)).map_err(|_| invalid("the signature does not match"))?;
    let m: Manifest = serde_json::from_slice(manifest).map_err(|e| invalid(&e.to_string()))?;
    if m.format != "taglio-update" {
        return Err(invalid("it is not an update manifest"));
    }
    if now > m.expires {
        return Err(invalid("it has expired; check the date of this computer or try again later"));
    }
    let https = |u: &str| u.starts_with("https://");
    if !m.downloads.iter().map(|d| &d.url).chain(&m.notes_url).all(|u| https(u)) {
        return Err(invalid("it contains an address that is not https"));
    }
    if m.downloads.iter().any(|d| d.sha256.len() != 64 || !d.sha256.bytes().all(|b| b.is_ascii_hexdigit())) {
        return Err(invalid("a checksum is not valid"));
    }
    Ok(m)
}
/// `os` and `arch` are normally the constants in `std::env::consts`. A release is never replaced
/// by a pre-release unless `pre_releases` is set or `current` is a pre-release itself.
pub fn check(
    current: &str,
    manifest: &[u8],
    sig: &[u8],
    public_key: &[u8; 32],
    now: Time,
    (os, arch): (&str, &str),
    pre_releases: bool,
) -> Result<UpdateStatus> {
    let m = verify(manifest, sig, public_key, now)?;
    let (own, new): (Version, Version) = (current.parse()?, m.version.parse()?);
    if new <= own || !(new.pre.is_empty() || pre_releases || !own.pre.is_empty()) {
        return Ok(UpdateStatus::UpToDate);
    }
    let download = m.downloads.into_iter().find(|d| d.os == os && d.arch == arch);
    Ok(UpdateStatus::Available { version: new, published: m.published, notes: m.notes, notes_url: m.notes_url, download })
}
/// Compares a downloaded file with the signed manifest.
pub fn matches(d: &Download, file: &[u8]) -> bool {
    file.len() as u64 == d.size && sha256(file).eq_ignore_ascii_case(&d.sha256)
}
pub fn sha256(b: &[u8]) -> String {
    use sha2::{Digest, Sha256};
    Sha256::digest(b).iter().map(|b| format!("{b:02x}")).collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use ed25519_dalek::{Signer, SigningKey};
    use proptest::prelude::*;
    fn now() -> Time {
        "2026-10-01T00:00:00Z".parse().unwrap()
    }
    fn json(version: &str, url: &str) -> Vec<u8> {
        format!(
            r#"{{"format":"taglio-update","version":"{version}","published":"2026-09-01T00:00:00Z","expires":"2026-12-01T00:00:00Z",
            "notes":"New","downloads":[{{"os":"linux","arch":"x86_64","url":"{url}","size":3,"sha256":"{}"}}]}}"#,
            "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad"
        )
        .into_bytes()
    }
    fn run(key: &SigningKey, current: &str, m: &[u8], pre: bool) -> Result<UpdateStatus> {
        check(current, m, &key.sign(m).to_bytes(), key.verifying_key().as_bytes(), now(), ("linux", "x86_64"), pre)
    }
    #[test]
    fn signed_updates() {
        let k = SigningKey::from_bytes(&[7; 32]);
        let m = json("1.3.0", "https://example.org/t");
        let UpdateStatus::Available { version, download: Some(d), .. } = run(&k, "1.2.9", &m, false).unwrap() else { panic!() };
        assert_eq!(version.to_string(), "1.3.0");
        assert!(matches(&d, b"abc") && !matches(&d, b"abd"));
        assert_eq!(run(&k, "1.3.0", &m, false).unwrap(), UpdateStatus::UpToDate);
        assert_eq!(run(&k, "2.0.0", &m, false).unwrap(), UpdateStatus::UpToDate);
        let beta = json("1.3.0-beta.1", "https://example.org/t");
        assert_eq!(run(&k, "1.2.0", &beta, false).unwrap(), UpdateStatus::UpToDate);
        assert!(matches!(run(&k, "1.2.0", &beta, true).unwrap(), UpdateStatus::Available { .. }));
        let hex: String = k.sign(&m).to_bytes().iter().map(|b| format!("{b:02x}")).collect();
        assert!(verify(&m, format!("{hex}\n").as_bytes(), k.verifying_key().as_bytes(), now()).is_ok());
    }
    #[test]
    fn rejections() {
        let k = SigningKey::from_bytes(&[7; 32]);
        let m = json("1.3.0", "https://example.org/t");
        let (sig, key) = (k.sign(&m).to_bytes(), *k.verifying_key().as_bytes());
        let mut changed = m.clone();
        changed[40] ^= 1;
        assert!(verify(&changed, &sig, &key, now()).is_err());
        assert!(verify(&m, &sig, SigningKey::from_bytes(&[8; 32]).verifying_key().as_bytes(), now()).is_err());
        assert!(verify(&m, b"short", &key, now()).is_err());
        assert!(verify(&m, &[b'z'; 128], &key, now()).is_err());
        assert!(verify(&m, &sig, &key, now() + chrono::Duration::days(365)).is_err());
        assert!(run(&k, "1.0.0", &json("1.3.0", "http://example.org/t"), false).is_err());
        assert!(run(&k, "1.0.0", &json("soon", "https://example.org/t"), false).is_err());
        assert!(run(&k, "1.0.0", br#"{"format":"other"}"#, false).is_err());
    }
    #[test]
    fn version_order() {
        let order = [
            "1.0.0-alpha",
            "1.0.0-alpha.1",
            "1.0.0-alpha.beta",
            "1.0.0-beta",
            "1.0.0-beta.2",
            "1.0.0-beta.11",
            "1.0.0-rc.1",
            "1.0.0",
            "1.0.10",
            "1.10.0",
            "2.0.0",
        ];
        let v: Vec<Version> = order.iter().map(|s| s.parse().unwrap()).collect();
        assert!(v.windows(2).all(|w| w[0] < w[1]));
        assert_eq!("1.0.0+build".parse::<Version>().unwrap(), "1.0.0".parse().unwrap());
        for bad in ["", "1", "1.2", "1.2.3.4", "v1.2.3", "1.2.+3", "1.2.3-", "1.2.3-a..b", "1.2.99999999999999999999999"] {
            assert!(bad.parse::<Version>().is_err(), "{bad}");
        }
    }
    proptest! {
        #[test]
        fn text_round_trip(a in 0u64.., b in 0u64.., c in 0u64.., pre in "([a-z0-9]{1,4}(\\.[a-z0-9]{1,4}){0,2})?") {
            let s = if pre.is_empty() { format!("{a}.{b}.{c}") } else { format!("{a}.{b}.{c}-{pre}") };
            prop_assert_eq!(s.parse::<Version>().unwrap().to_string(), s);
        }
    }
}
