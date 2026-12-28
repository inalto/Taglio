//! Makes the signing key and the signed manifest that tells installed copies about a new version.
//!
//!     release key <key file> <public key file>
//!     release sign <key file> <version> <notes file> <folder with the packages> <manifest>
//!
//! The key file is the only thing that can sign updates: keep it private and keep a copy.
use ed25519_dalek::{Signer, SigningKey};
use std::error::Error;
use std::fs;
use std::io::Write;
use taglio_library::updates::{self, Download, Manifest};

const PAGE: &str = "https://github.com/inalto/Taglio/releases";
/// An old manifest stops working after this time, so sign a new one at least once a year.
const DAYS: i64 = 400;

fn hex(b: &[u8]) -> String {
    b.iter().map(|b| format!("{b:02x}")).collect()
}
fn main() -> Result<(), Box<dyn Error>> {
    let a: Vec<String> = std::env::args().skip(1).collect();
    match a.iter().map(String::as_str).collect::<Vec<_>>()[..] {
        ["key", key, public] => {
            let mut secret = [0; 32];
            getrandom::fill(&mut secret).map_err(|e| e.to_string())?;
            // Never overwrites: a lost key cannot be replaced in copies already installed.
            fs::File::create_new(key)?.write_all(format!("{}\n", hex(&secret)).as_bytes())?;
            fs::write(public, format!("{}\n", hex(SigningKey::from_bytes(&secret).verifying_key().as_bytes())))?;
        }
        ["sign", key, version, notes, folder, manifest] => {
            let secret = updates::public_key(&fs::read_to_string(key)?).ok_or("the key file is not valid")?;
            let key = SigningKey::from_bytes(&secret);
            let mut downloads = vec![];
            for (os, arch, name) in [
                ("windows", "x86_64", format!("taglio-{version}-setup.exe")),
                ("macos", "aarch64", format!("Taglio-{version}-macos-arm64.dmg")),
                ("linux", "x86_64", format!("taglio-{version}-linux-x86_64.tar.gz")),
            ] {
                let b = fs::read(std::path::Path::new(folder).join(&name)).map_err(|e| format!("{name}: {e}"))?;
                downloads.push(Download {
                    os: os.into(),
                    arch: arch.into(),
                    url: format!("{PAGE}/download/v{version}/{name}"),
                    size: b.len() as u64,
                    sha256: updates::sha256(&b),
                });
            }
            let now = chrono::Utc::now();
            let m = Manifest {
                format: "taglio-update".into(),
                version: version.into(),
                published: now,
                expires: now + chrono::Duration::days(DAYS),
                notes: fs::read_to_string(notes)?.trim().into(),
                notes_url: Some(format!("{PAGE}/tag/v{version}")),
                downloads,
            };
            let b = serde_json::to_vec_pretty(&m)?;
            let sig = hex(&key.sign(&b).to_bytes());
            updates::verify(&b, sig.as_bytes(), key.verifying_key().as_bytes(), now)?;
            fs::write(manifest, &b)?;
            fs::write(format!("{manifest}.sig"), sig)?;
        }
        _ => return Err("usage: see the first lines of examples/release.rs".into()),
    }
    Ok(())
}
