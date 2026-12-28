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
