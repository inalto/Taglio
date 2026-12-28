# G-code profile reference

A profile decides which text Taglio writes. Profiles are JSON files and can inherit from another profile. Edit them under **Settings → G-code profiles**.

```json
{
  "version": 1,
  "name": "My GRBL",
  "description": "GRBL with a lamp on M7",
  "inherits": "GRBL 1.1 laser (M4)",
  "settings": { "decimals": 2 },
  "blocks": { "air_on": "M7", "air_off": "M9" }
}
```

A block that is not listed comes from the parent. An empty string removes the block of the parent. A profile is refused if a variable is unknown, a brace is not closed or a block uses a variable that is not available there. The message contains the line and the column.

## Syntax

- `{name}` inserts a value. If the value is missing, the job cannot be written.
- `{name?}` leaves out the whole word if the value is missing or has not changed.
- `{{` and `}}` are literal braces.

## Variables

| Variable | Meaning |
| --- | --- |
| `x` `y` `z` | target position |
| `i` `j` | arc centre relative to the start |
| `speed` | speed in mm/s |
| `feed` `feedrate` | speed in the feed unit of the profile |
| `power` | power on the scale of the device |
| `rpm` | same value as `power`, for spindle commands |
| `dwell` | waiting time in the dwell unit of the profile |
| `tool` | number of the operation |
| `frequency` `q_pulse` | pulse frequency in kHz and pulse length in ns |
| `laser_on_delay` `laser_off_delay` `mark_end_delay` `polygon_delay` | galvo timing in microseconds |
| `probe_x` `probe_y` `probe_z` | targets of a probing move |
| `operation` `pass` | name of the operation and number of the pass |
| `laser_mode` | `M3` or `M4` |

## Blocks

| Block | Used |
| --- | --- |
| `on_connect` | after connecting |
| `home`, `focus_z`, `probe_z`, `zero_all`, `zero_x`, `zero_y`, `zero_z` | manual commands |
| `user_start`, `user_end` | at the beginning and the end of a job |
| `tool_on`, `tool_off`, `tool_change` | laser mode on, off, change of operation |
| `fire_on`, `fire_off` | test fire |
| `air_on`, `air_off` | air assist |
| `layer_start`, `layer_end` | around each processing step |
| `pierce`, `cut_move`, `arc_cw`, `arc_ccw`, `raster_move` | moves with the beam |
| `rapid_move`, `safe_rapid` | moves without the beam |
| `abort`, `pause`, `resume`, `get_position` | sent immediately by the session |
| `dwell`, `job_end` | wait, end of the program |

## Settings

| Setting | Meaning | Default |
| --- | --- | --- |
| `decimals`, `power_decimals` | digits after the point | 3, 1 |
| `units` | `Mm` or `Inch` | `Mm` |
| `relative` | incremental coordinates (G91) | `false` |
| `dwell_unit` | `Seconds` or `Milliseconds` | `Seconds` |
| `feed_unit` | `PerMinute` or `PerSecond` | `PerMinute` |
| `power_mode` | `Constant` (M3) or `Dynamic` (M4 where the operation asks for it) | `Constant` |
| `line_ending` | `Lf` or `CrLf` | `Lf` |
| `comments` | `None`, `Semicolon`, `Parentheses` | `Semicolon` |
| `line_numbers` | line numbers with checksum as in Marlin | `false` |
| `modal_suppression` | leave out unchanged optional words | `true` |
| `modal_motion` | leave out a repeated G0, G1, G2, G3 | `false` |
| `realtime_characters` | `?`, `!`, `~` act immediately and may not occur in lines | `false` |
| `max_line_length` | longest line | 255 |
| `preamble` | additional modal words at the beginning | empty |
| `machine_system`, `user_system` | work coordinate systems, for example `G54`, `G55` | empty |
| `file_extension` | extension of exported files | `gcode` |

An exported job stores a copy of the resolved profile in the metadata file next to it, so later changes of the profile do not affect old jobs.
