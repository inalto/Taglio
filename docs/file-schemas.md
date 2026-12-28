# File schemas

All files are original formats of Taglio. Every one carries a version. A newer version than the program knows is
refused; an older one is migrated step by step. All lengths are millimetres, Y points up.

## Project: `.taglio`

A ZIP archive (deflate):

| Entry | Content |
| --- | --- |
| `manifest.json` | `format` = `taglio-project`, `schema`, `app_version`, and for recovery copies `autosave` (original file, time) |
| `project.json` | the document, see below |
| `resources/<uuid>` | bytes of each picture or model, checked against the SHA-256 in `project.json` |

Saving writes a temporary file beside the target, flushes it, keeps the previous version as a backup and renames. The
same project always gives the same bytes. Limits on reading: 100 000 entries, 1 GiB per entry, 4 GiB in total.

Main members of `project.json` (the types are in `taglio-document`, which is the reference):

| Member | Meaning |
| --- | --- |
| `schema`, `id`, `name` | version, UUID, title |
| `workspace` | width and height |
| `units`, `speed_units`, `grid`, `guides` | display only |
| `shapes` | list in drawing order: `id`, `operation`, `visible`, `locked`, `priority`, `cut_last`, `transform` (six numbers a b c d e f), `kind` |
| `kind.type` | `path`, `rect`, `ellipse`, `polygon`, `text`, `barcode`, `bitmap`, `model`, `group`, `array` |
| `operations` | `id`, `name`, `color`, flags and `layers` (one or more processing steps with speed, power, passes, …) |
| `job`, `optimization`, `rotary`, `print_and_cut`, `variables`, `material_height` | everything else that shapes the job |
| `notes`, `show_notes_on_open`, `checklist` | text for people |
| `resources` | per UUID: name, original path, SHA-256 |

Path nodes hold a point and the segment to the next node: `"Line"`, `{"Arc":{"bulge":b}}` (tangent of a quarter of the
angle, positive counter-clockwise) or `{"Cubic":{"c1":…,"c2":…}}`.

## JSON files

One object: `{"format": "...", "version": n, "data": …}`, written like projects with one previous version (`.bak`).

| File | Content |
| --- | --- |
| `preferences.json` | settings, devices, window layouts, picture presets, own G-code profiles |
| `*.taglio-materials` | material library |
| hotkey file | only the changed shortcuts |
| machine backups | settings of a controller with date and origin |
| device profile, G-code profile, picture presets | exported singly from the interface |

## Archives

- `*.taglio-art`: ZIP with an index, one project fragment and one thumbnail per item.
- `*.taglio-bundle`: ZIP with a manifest and one entry per chosen section. The content is shown before it is applied.
- Support archive: ZIP with only the entries the user approved.

## Simulator trace

`taglio-sim run job.gcode --trace trace.json` writes one JSON object with `"simulator": true` and every movement: from,
to, power in percent, speed in mm/s, Z, air assist, rapid or not. `samples/traces` has examples.
