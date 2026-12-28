# Taglio architecture

## Dependency direction

```
taglio-geometry  <- taglio-document <- taglio-text, taglio-raster, taglio-io, taglio-device,
                                       taglio-camera, taglio-production, taglio-library
taglio-raster    <- taglio-planner
everything       <- taglio-app (egui) and the headless `taglio-sim` tool
```

Only `taglio-app` may depend on egui, eframe or other UI crates. `unsafe` is forbidden in the whole
workspace. Domain crates do not depend on each other except as drawn above.

## Conventions

- Lengths are millimetres in `f64`, +X right, +Y up, workspace origin bottom-left, angles in degrees
  counter-clockwise at API boundaries. Machine space is reached only through
  `ToolpathPlan::placement` and `DeviceProfile::to_machine`.
- Speeds are mm/s, power is percent (`Percent`) or hundredths of a percent (`plan::Power`).
- Identity is a UUID newtype, never a list position.
- Results are deterministic for the same input, settings and seed. Do not iterate over `HashMap`s
  when the order reaches the output. Do not read the clock inside domain code: pass it in.
- Texts of the interface go through `tr(key, english)`; run `tools/strings.py` after a change. Messages of the planner, the
  rotary and the start check are translated in `messages.rs`; other messages of the libraries appear in English.
- Errors are `thiserror` enums whose messages say what happened and what to do. Never truncate,
  clamp or ignore silently: return an error or a warning.
- Long operations take `&mut dyn FnMut(f64) -> bool`: progress 0..=1, return `false` to cancel.
- No `unwrap`/`expect`/`panic!` on data that comes from files, devices or users.
- Simulated results are labelled `SIMULATOR`. Unsupported is an explicit error.
- Clean room: implement from public standards and this repository only. Never open the reference
  application, its files, or the analysis material outside this repository.
- Comments explain why, in few words. English in code and default UI text.
