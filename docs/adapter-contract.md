# Device adapter contract

An adapter connects a controller family to the planner's neutral `ToolpathPlan`. The trait and the registry are in `crates/taglio-device/src/adapters.rs`.

## Duties

1. **Describe itself honestly.** `descriptor()` lists transports, capabilities and a support level for every `OperationKind`. The levels are `Unsupported(reason)`, `Experimental`, `SimulatorTested` and `HardwareVerified`.
2. **Refuse what it cannot do.** An unsupported operation returns an error with adapter, operation and reason. It does not produce an empty file or a partial result.
3. **Encode deterministically.** The same plan, profile and options give the same bytes.
4. **Never guess.** Encoders are written from public documentation of the controller. A protocol without such documentation stays unsupported.
5. **Keep power and motion together.** No line may leave the beam on after the job, after an error or during a rapid move.

## Raising a support level

- `SimulatorTested`: automated tests run the operation against the simulator and check the resulting trace.
- `HardwareVerified`: a written test record names the controller, firmware version, date and person. Add it to `docs/hardware-tests/` and refer to it in the notes of the descriptor. No such record exists so far.

## Adding an adapter

1. Add an entry to `registry()`.
2. For a G-code controller, add a profile to `builtin_profiles()` and choose the `Dialect` that decides how acknowledgements, status and real-time commands work.
3. For another protocol, implement `Adapter` and a `Transport`-based session, and add a matching simulator.
4. Add golden files and simulator tests.
5. Regenerate the support matrix with `cargo run -p taglio-app -- --write-support-matrix docs/support-matrix.md`.
