# Safety model

Software cannot make a laser safe. Taglio assumes that the machine has its own emergency stop, interlocks and extraction, and that an operator is present.

## Rules and where they are enforced

| Rule | Enforced in |
| --- | --- |
| A job starts only from the state Ready and with a `StartToken` that belongs to this session, this job and this machine state. The token becomes invalid when the state, the origin or the settings change. | `taglio-device/src/session` |
| A plan with errors cannot be encoded. | `taglio-planner` diagnostics, `taglio-device/src/gcode/encode.rs` |
| Rapid moves always carry zero power. | planner, encoder, simulator check |
| Framing and jogging are beam-free. | `session/engine.rs` |
| Pause turns the beam off. | feed hold and laser mode (GRBL), `M5` (Marlin) |
| Stop has priority over queued lines and does not wait for acknowledgements. | `session/engine.rs` |
| After an alarm, a restart, a lost link or a missing acknowledgement the job has failed. It is never resumed automatically. | `State::Faulted`, `State::Unknown`, `Command::Reconcile` |
| A job counts as finished only when every line was acknowledged and the machine reported standing still. | `JobOutcome` |
| Serial counters move only after a finished job. | `taglio-production` batch journal |
| Test fire is limited in power and duration by constants that no setting can raise. | `session/mod.rs` |
| The console refuses lines that would switch the beam on, unless this was allowed explicitly. | `session/engine.rs` |
| A continuous jog ends by itself when it is not renewed. | `session/engine.rs` |
| The integration bridge can deliver files, but cannot start jobs or move the machine. | `taglio-library/src/bridge.rs` |

## Simulation

A session on the simulator reports `simulator: true`. The user interface marks it with the word SIMULATOR, audit entries begin with it, and exported traces contain it.

## Unsupported operations

An adapter answers an operation that it does not support with an error that names the adapter, the operation and the reason. No file is written and no state changes. See [support-matrix.md](support-matrix.md).

## Limits of these measures

- After a lost connection the controller may still execute the moves in its buffer. Taglio keeps the buffer short but cannot recall them.
- When that buffer runs empty with the beam in constant-power mode (`M3`), many controllers leave the beam on while the head stands still. Taglio therefore uses `M4` (power follows speed, off at standstill) for every operation, images included, on devices that declare `Power follows speed`. On devices without it this hazard remains: use the emergency stop.
- Without homing, the position on the screen is what the controller claims.
- A job on the memory card of a Marlin board goes on without the computer. After a lost connection Taglio refuses everything but a stop. Restarting Taglio loses that knowledge: look at the machine.
- Marlin has no feed hold. A pause waits for the moves already queued.
- Nothing has been verified on hardware.
