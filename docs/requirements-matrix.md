# Requirements matrix

Every `FR-*` item of the specification, where it is implemented, how it is checked and what is open.

**Status**

- **tested**: implemented, and automated tests cover the behaviour (not every click in the interface).
- **implemented**: implemented and compiled in, but only parts have automated tests. Treat it as untried.
- **partial**: some of the item is missing; the last column says what.
- **unsupported**: not available. The program says so.

Nothing in this table was verified on a physical machine, camera, rotary or galvo. Taglio does not have
full parity with any other product.

Short names: `doc` = taglio-document, `geo` = taglio-geometry, `plan` = taglio-planner, `ras` = taglio-raster,
`dev` = taglio-device, `cam` = taglio-camera, `prod` = taglio-production, `lib` = taglio-library, `app` = taglio-app.
`S1`–`S7` are the end-to-end scenarios in `crates/taglio-app/tests/scenarios.rs`.

| Item | Status | Modules | Tests | Open points |
| --- | --- | --- | --- | --- |
| FR-A01 Project lifecycle | tested | io `native`, app `app`, `dialogs` | io `native`, `robust`; S2 | Several windows are separate processes that do not share an unsaved clipboard |
| FR-A02 Clipboard, history | tested | doc `editor` | doc `editing` | |
| FR-A03 Canvas | implemented | app `canvas`, `scene`, `overlays` | benchmark (hit test, display) | |
| FR-A04 Selection | tested | doc `editor`, app `tools` | doc `duplicates_and_selection_queries` | |
| FR-A05 Creation tools | implemented | app `tools`; text `barcode` | text; S1 | |
| FR-A06 Node editor | tested | geo `edit`, app `tools` | geo; S1 | |
| FR-A07 Shape conversion | tested | geo `hygiene`, doc `arrange` | geo; doc | |
| FR-A08 Path hygiene | tested | geo `hygiene` | geo; doc | |
| FR-A09 Shape properties | implemented | app `panels`, doc `editor` | doc | |
| FR-A10 View modes | implemented | app `canvas`, `scene` | benchmark | Detail is reduced automatically with the zoom; there is no manual coarse/smooth switch |
| FR-B01 Alignment | tested | doc `arrange` | `alignment_and_distribution` | |
| FR-B02 Distribution | tested | doc `arrange` | same | |
| FR-B03 Grouping, order | tested | doc `arrange` | `group_ungroup_keeps_positions`, `auto_group_nests_by_containment` | |
| FR-B04 Transform | tested | doc `editor`, app `tools` | doc; geo `inverse_transform_restores` | |
| FR-B05 Geometry operations | tested | geo `boolean`, `edit`, `hygiene` | geo; `boolean_and_locked` | |
| FR-B06 Grid arrays | tested | doc `resolve`, `shape` | `arrays`; S2 | |
| FR-B07 Circular arrays, copies along paths | tested | doc `resolve` | `arrays` | Copies along a path are created at once; circular arrays stay editable |
| FR-B08 Nesting | tested | geo `nest` | geo; S2 | Holes of parts are not filled with other parts |
| FR-B09 Deformation | tested | geo `warp`, prod `rotary` | geo; S6 | |
| FR-B10 Productivity tools | implemented | prod `shapes`, `center`, `jog`; app `production` | prod | No game controller on Linux; mapping cannot be edited in the interface; never tried with a real controller |
| FR-B11 3D and depth objects | tested | ras `mesh` | ras `mesh` | Source formats chosen: STL and height-map images. Semantics of other products unknown |
| FR-C01 Font system | tested | text `fonts`, `shx` | text | Shaping for joined scripts, both directions and ligatures. SHX is tested with generated files only |
| FR-C02 Text layout | tested | text `layout` | text | |
| FR-C03 Variable text | tested | text `variables` | text; S2 | |
| FR-C04 Production batches | tested | prod `batch`, app `production` | prod; S6 | |
| FR-C05 Barcodes | tested | text `barcode` | text (read back with a decoder) | Never scanned from engraved material |
| FR-D01 Raster import, cache | tested | ras `decode`, app `commands` | ras `bitmap` | The first frame of animations is used |
| FR-D02 Adjustments | tested | ras `render` | ras `bitmap` | |
| FR-D03 Dithering, output | tested | ras `dither` | `golden_dither_patterns` | |
| FR-D04 Masks, crops | tested | ras `mask`, app `commands` | `masks_and_crop` | |
| FR-D05 Tracing | tested | ras `trace` | ras `trace`; S1 | One colour per call |
| FR-E01 Palette, operations | implemented | doc `operation`, app `panels` | `deleting_an_operation_handles_artwork` | |
| FR-E02 Process modes | tested | plan | plan | |
| FR-E03 Common settings | tested | doc `operation`, plan | plan | |
| FR-E04 Vector settings | tested | plan `vector` | plan; S3 | Perforated tabs are defined by length on the material, not by pulse time |
| FR-E05 Fill, raster settings | tested | plan `fill`, `raster` | plan | |
| FR-E06 Machine-specific settings | tested | doc `operation`, dev `gcode` | `frequency_is_sent_where_supported`, `galvo_delays_need_the_capability_and_a_command` | Frequency, pulse length and galvo delays are sent through variables of a G-code profile that the user writes for the laser source; without such a profile they are refused |
| FR-E07 Material library | tested | lib `materials` | lib | The interface resolves import conflicts by keeping both versions; choosing per item exists in the library only |
| FR-F01 Planner | tested | plan | plan; S1–S7 | |
| FR-F02 Ordering | tested | plan `order` | `inner_contours_come_first`, `cut_last_priority_and_travel` | |
| FR-F03 Start, travel optimisation | tested | plan `order` | `choose_start_and_direction_reduce_travel` | |
| FR-F04 Cut semantics | tested | plan `vector` | plan; S3 | |
| FR-F05 Fill semantics | tested | plan `fill`, `raster` | plan | |
| FR-F06 Time model | tested | plan `time` | `time_model_matches_hand_calculation` | Always shown as an estimate; never compared with a real machine |
| FR-F07 Validation, cancellation | tested | plan | `cancellation_and_memory_guard` | |
| FR-G01 Animated preview | implemented | plan `preview`, app `preview` | `preview_timeline`; S1 | |
| FR-G02 Inspection | implemented | app `preview` | | |
| FR-G03 Selection output | tested | plan | `selection_only_and_origins`; S3 | |
| FR-G04 Design output | tested | io | io | Never opened in other CAD programs |
| FR-G05 CAM output | tested | dev `gcode` | dev `gcode`; S1 | |
| FR-G06 Printing | implemented | app `dialogs`, io `pdf` | io `pdf` | Makes a PDF and hands it to the system's print command |
| FR-H01 Profiles | tested | dev `adapters`, app `settings` | `device_profiles_round_trip`, `identifying_moves_nothing` | Discovery never ran with a real board |
| FR-H02 Connections | partial | dev `transport` | `tcp_session_against_the_server`, `serial_session_over_a_pseudo_terminal` (Linux), `http_sign_in` | Serial was tested over a pseudo-terminal on Linux only, never with a real port. HTTP signs in with the Basic scheme; there is no TLS |
| FR-H03 Protocol families | partial | dev `adapters` | `every_dialect_reproduces_the_plan` | GRBL, GRBL-M3, FluidNC, Marlin, Smoothieware, LinuxCNC files and custom G-code. The other families are unsupported, see [unknowns](unknowns.md) |
| FR-H04 Support matrix | tested | dev `adapters` | `registry_is_honest`; S7 | [support-matrix.md](support-matrix.md) |
| FR-H05 Job lifecycle | tested | dev `session` | dev `session`; S4 | |
| FR-H06 Position, origin | tested | dev `session`, app `machine` | `jobs_from_user_origin_and_current_position` | |
| FR-H07 Jogging, framing | tested | dev `session` | `jogging`, `frame_is_dark_and_bounded`, `pointer_needs_the_capability_and_low_power` | |
| FR-H08 Controller files | partial | dev `session`, `session::engine::card` | `files_on_the_controller`, `marlin_runs_a_job_from_the_card`, `a_card_job_stops_and_a_changed_file_never_starts` | Memory card of Marlin boards, against the simulator only. Marlin has no command to read a file back. Other boards: none |
| FR-H09 Console, macros | tested | dev `session` | `console_and_macros_are_guarded` | |
| FR-H10 Machine settings, firmware | partial | dev `session::settings`, lib `machine_backups` | `settings_backup_and_restore` | GRBL settings against the simulator; none for Marlin. Firmware upload is not implemented for any device |
| FR-H11 Vendor workflows | unsupported | dev `adapters` | `registry_is_honest` | Needs authorised procedures. Test fire exists for G-code devices |
| FR-I01 Command blocks | tested | dev `gcode::profile` | dev `gcode` | |
| FR-I02 Variables | tested | dev `gcode::template` | `template_diagnostics_have_positions` | |
| FR-I03 Profiles | tested | dev `gcode::profile`, app `settings` | `inheritance_overrides_and_cycles` | |
| FR-I04 Serial, stream settings | implemented | dev `transport` | `settings_variants_reproduce_the_plan` | |
| FR-I05 Streamer | tested | dev `session::engine` | dev `session` | A Marlin resend request stops the job |
| FR-I06 Generator correctness | tested | dev `gcode::encode` | golden tests in dev `gcode` | |
| FR-J01 Camera capture | partial | cam `source`, `http`, `external` | cam (synthetic) | Local cameras need the separate program ffmpeg; never tried with a real camera |
| FR-J02 Lens calibration | tested | cam `calibrate` | cam; S5 | Chessboard and circle patterns, own implementation; no AprilTag |
| FR-J03 Alignment | tested | cam `align` | cam; S5 | The interface uses four marks, which cannot show the accuracy |
| FR-J04 Camera variants | tested | cam `align`, `stitch` | cam | |
| FR-J05 Print and cut | tested | cam `print_and_cut`, plan | S5 | |
| FR-K01 Rotary setup | implemented | prod `rotary`, app `panels` | prod; `lens_correction_and_rotary_view` | The A axis cannot be moved by any adapter |
| FR-K02 Rotary output | tested | prod `rotary`, app `panels`, `preview` | prod; S6 | Continuous on X or Y, in steps on Z with cylinder correction; the panel shows the artwork on the object. Never tried on a real rotary |
| FR-K03 Galvo correction | partial | prod `galvo`, app `galvo` | prod `a_corrected_plan_lands_where_it_was_designed`; `lens_correction_and_rotary_view` | Guided measurement; the correction is applied to every job of the device. Works for galvo heads that take G-code. Vendor correction files are unsupported |
| FR-K04 Galvo process | partial | prod `generators`, dev `gcode` | prod; dev `gcode` | Pulse and delay settings reach heads that take G-code. No output to the proprietary galvo controllers |
| FR-K05 Repeat marking | tested | prod `batch` | prod; S6 | No adapter reports controller inputs |
| FR-K06 Feeder | tested | prod `feeder`, app `production` | prod (simulated feeder) | Moves an unused axis; vendor feeders unsupported |
| FR-K07 Test generators | tested | prod `generators` | prod | |
| FR-L01 Art library | tested | lib `art` | lib | |
| FR-L02 Preferences | tested | lib `prefs`, `bundles` | lib | |
| FR-L03 Backups | tested | lib `prefs`, `machine_backups`, io `native` | lib; io | |
| FR-L04 Hotkeys, layout | tested | lib `hotkeys`, app `panels` | lib; `layouts_contain_the_canvas_and_survive_saving` | |
| FR-L05 Localisation | partial | lib `i18n`, app `messages`, `tools/strings.py` | lib; `tools/strings.py --check`; `the_window_is_mirrored_for_arabic` | 32 catalogues. English and Italian cover the interface and the common error messages; rare ones appear in English. The other languages cover menus and common words. No translation was reviewed by a native speaker. The window is mirrored for right-to-left languages, but the inside of panels is not, because the interface library cannot mirror its grids; a screen reader gets such texts in the order seen |
| FR-L06 Beginner mode, accessibility | implemented | app `panels`, `theme` | `interface` (finds buttons by their accessible names) | Never tried with a screen reader |
| FR-L07 Notes, checklist, help | tested | lib `checklist`, `updates`, app `settings`, `update` | lib, app | Updates are signed and installed after a confirmation; see [releasing](releasing.md) |
| FR-L08 Support archive | tested | lib `support` | lib | |
| FR-L09 External design integration | partial | lib `bridge`, `plugins` | lib; `inkscape_extension`, `send_command` | Extension for Inkscape, tested with version 1.x on Windows. The macro for CorelDRAW was never run. [plugins](../plugins/README.md) |
| FR-L10 Support links | implemented | app `settings` | | Help is built in; there are no links to other vendors |

## Scenarios

| Scenario | Test |
| --- | --- |
| 1. SVG and photo, edit, trace, bent text and QR code, preview, G-code, simulator | `s1_from_svg_and_photo_to_the_simulator` |
| 2. Array with variable text, nesting, save and reopen | `s2_array_with_variable_text_nests_and_survives_saving` |
| 3. Several passes with kerf, tabs, leads, from a selection | `s3_multi_pass_cut_from_a_selection` |
| 4. Alarm and lost connection while engraving | `s4_alarm_and_lost_connection_during_a_raster` |
| 5. Camera calibration, overlay, print and cut | `s5_camera_overlay_and_print_and_cut` |
| 6. Rotary and a cancelled series with serial numbers | `s6_rotary_and_a_cancelled_serial_batch` |
| 7. Unsupported devices and formats | `s7_unsupported_devices_and_formats_say_so` |

The scenarios call the same functions as the interface. `crates/taglio-app/tests/interface.rs` also shows every panel,
every settings page and several dialogs, and clicks through one whole path: first start, simulator, connect, start,
confirm, end of the job. Other buttons and dialogs were not clicked by a test.

`samples/traces` holds a golden project with G-code and simulator trace for vector, fill, raster, multi-pass, rotary and
selection-only output; `crates/taglio-app/tests/golden.rs` compares them.
