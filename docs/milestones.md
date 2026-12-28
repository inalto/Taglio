# Milestone reports

What was done and checked per phase of the specification. "Checked" means automated tests unless something else is said.
No phase was checked on a physical machine.

| Phase | State | Evidence | Not done |
| --- | --- | --- | --- |
| 0. Architecture and safety harness | done | Workspace with ten crates, CI definition, simulator, architecture and safety documents | The CI definition has never run on a server; its steps were run by hand |
| 1. Document and editor | done | taglio-geometry, taglio-document and io `native` tests; S2 | Only one path through the interface is clicked by a test |
| 2. Import, export, text, images, operations | done with gaps | taglio-io, taglio-text, taglio-raster, taglio-library tests; own readers check written files, partly with Python libraries | Files were not opened in commercial CAD programs. LBRN, RD, SCPro, EPS and DWG are unsupported |
| 3. Planner, preview, output | done | taglio-planner tests; six golden projects in `samples/traces` whose simulator traces equal the plan | |
| 4. G-code devices | done against the simulator | taglio-device `gcode` and `session` tests with faults; S1, S3, S4 | Real serial ports and controllers |
| 5. Advanced design and camera | done with synthetic pictures | taglio-camera tests; S5 | Real cameras |
| 6. Rotary, tests, feeders, series | done in simulation | taglio-production tests; S6 | Real rotaries and feeders; the A axis cannot be driven |
| 7. Proprietary and galvo adapters | **blocked** | S7 checks that the program refuses them with a reason | Everything that needs vendor documents, see [unknowns](unknowns.md). Galvo correction is calculated but no device uses it |
| 8. Hardening | partial | Damaged-file corpus, recovery and migration tests, benchmarks, packages for three systems | Native review of translations, test with a screen reader, signed packages, hardware tests |

Full parity with the scope of the specification is **not** reached. The [requirements matrix](requirements-matrix.md) lists
every gap.

## Runs on the three systems, 28 December 2026

| System | Tests | Program and package |
| --- | --- | --- |
| Windows 11, x86-64, Rust 1.100 | 462 passed, including the extension in Inkscape 1.3 | Window opened, also mirrored in Arabic and Hebrew; an earlier ZIP and setup program of the same day were installed for one user, started, removed again |
| macOS, Apple M2, Rust 1.101 | 463 passed; the Inkscape test skips itself | Interface drawn with Metal without a window; DMG mounted, signature (ad hoc) and command-line parts checked. **The window itself was not seen**: only remote access without a desktop session was available |
| AlmaLinux 9.9, x86-64, Rust 1.99.1 | 464 passed; the Inkscape test skips itself | Archive installed under a private prefix, started on a virtual screen (X11), removed again. An earlier build of the same day also opened its window on Ubuntu 22.04 (Wayland, WSL). Needs glibc 2.34 |

`cargo fmt`, `cargo clippy -D warnings` and `tools/strings.py --check` pass. `cargo deny check` finds no vulnerability, but fails
because of four crates that are no longer maintained and not yet reviewed here: `paste` (from egui_dock), `zbus_names`,
`zvariant` and `zvariant_derive` (Linux only, from accesskit; merged into `zbus` 6). One timing test is ignored on
purpose. Two other unmaintained dependencies are accepted with a reason in `deny.toml`.
