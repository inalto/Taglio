# Taglio

Desktop program for designing artwork and running laser cutters and engravers, written in Rust for Windows, macOS and
Linux. Independent, clean-room work: no code, artwork, texts or file formats of other products are used.

**State: 0.2.0, not tried on any real machine.** All device support was tested against the built-in simulator only.
Proprietary controllers (Ruida, Trocen, EZCad and others) and proprietary project files are not supported, and the program
says so. Before the first real job read [docs/safety-model.md](docs/safety-model.md); never leave a laser unattended.

![Taglio with a sample project](docs/images/taglio.png)

## Start

```
cargo run --release -p taglio-app -- samples/sign.taglio
```

Needs Rust 1.95 or newer. On Linux also a C compiler; the file dialogs use the desktop portal. Without a machine, choose
the simulator in the device wizard and try everything with it.

| Program | Purpose |
| --- | --- |
| `taglio` | the application; `--data-dir FOLDER` keeps settings somewhere else |
| `taglio-sim` | simulator for G-code files or as a network device, with fault injection and traces |

```
cargo run -p taglio-device --bin taglio-sim -- run samples/traces/vector.gcode --trace trace.json
cargo run -p taglio-device --bin taglio-sim -- serve --tcp 127.0.0.1:2323 --fault alarm:200
```

## Documents

- For users: [user guide](docs/user-guide.md), [guida in italiano](docs/guida-utente.md), [safety](docs/safety-model.md)
- What works: [requirements matrix](docs/requirements-matrix.md), [devices and formats](docs/support-matrix.md),
  [open questions](docs/unknowns.md), [milestones](docs/milestones.md), [benchmarks](docs/benchmarks.md), [changelog](CHANGELOG.md)
- For developers: [architecture and coordinates](docs/architecture.md), [module contracts](docs/module-contracts.md),
  [file schemas](docs/file-schemas.md), [device adapters](docs/adapter-contract.md), [G-code templates](docs/gcode-templates.md),
  [bridge for other programs](docs/integration-bridge.md), [packaging](docs/packaging.md), [licences](docs/licences.md)

## Checks

```
cargo fmt --all --check
cargo clippy --workspace --all-targets --locked -- -D warnings
cargo test --workspace --locked
python tools/strings.py --check
cargo deny check
```

## Licence

MIT or Apache-2.0, at your choice.
