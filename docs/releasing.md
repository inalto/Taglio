# Releasing a version

Installed copies read `packaging/update/update.json` and `update.json.sig` from the branch `main`. They install only files
named there, and only if the signature matches `packaging/update/public-key.txt`, which is built into the program.

1. Set the version in `Cargo.toml` and `packaging/windows/taglio.iss`, and complete `CHANGELOG.md`.
2. Run all tests, then build the packages with `packaging/windows/build.ps1` and Inno Setup, `packaging/linux/build.sh` and
   `packaging/macos/build.sh`. Collect them in `dist`. The setup program must be called `taglio-<version>-setup.exe`.
3. Sign the manifest. The notes file is a short text shown to users:

       cargo run -p taglio-library --example release -- sign <key file> <version> <notes file> dist packaging/update/update.json

4. Create the GitHub release `v<version>` with the packages.
5. Commit and push the manifest **last**: from then on, copies in use offer the new version.

If a package is replaced later, for example by a signed disk image, sign the manifest again; otherwise the update is refused.

- The manifest is valid for 400 days. Sign it again before that, even without a new version.
- The key file is the only thing that can sign updates. Keep it out of the repository and keep a copy in a safe place. If it
  is lost, users must install the next version by hand; if it is stolen, publish a version with a new key at once.
- `update_url` in the preferences file points a copy to another manifest, for trying out a release before step 5.
