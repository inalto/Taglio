# Open questions

What the specification marks as unknown, how Taglio deals with it, where the answer comes from and how sure it is.
No guess is used as a hardware protocol.

| Topic | Decision in Taglio | Source | Confidence |
| --- | --- | --- | --- |
| Defaults, ranges and units of operation settings | Own values in mm, mm/s and percent, limited by the device profile | Own design | Certain for Taglio; the values are no recommendation for a material |
| Nesting, ordering, arc recognition, warps, time estimate | Own algorithms, described in the code | Own design, public geometry | Tested; differs from other products |
| LBRN, LBRN2 and related settings files | Not read or written; the program explains it | No authorised description | Blocked until there is one |
| RD, SCPro, SeaCAD, vendor correction files | Not read or written | No authorised description | Blocked |
| Ruida, Trocen/AWC, TopWisdom, JCZ/EZCad, BSL, xTool, Emblaser, FabKit, Cubiio, CanCam, iLaser, Gerbil-STM | Listed as unsupported with the reason | General knowledge, no vendor documents | Blocked: needs a protocol description or SDK that permits this use, and a machine |
| GRBL, FluidNC, Marlin, Smoothieware, LinuxCNC | Encoders and sessions written from knowledge of the public documentation, without looking every page up again | Public open-source projects | Medium: simulator only. Check the Marlin and Smoothieware blocks before using a machine |
| Camera patterns and limits | Chessboard and circle grids, four or more cross marks, warnings above fixed errors | Published camera models (Brown-Conrady, Kannala-Brandt) | Tested with synthetic pictures only |
| Rotary and feeder timing | The axis moves continuously, or in steps on Z; the feeder waits for the machine to stand still and then for a set time | Own design | Untested on hardware |
| Memory card of Marlin boards | Files are written only after the board confirms that the file is open, with line numbers and checksums, and compared by size | Public Marlin documentation | Medium: simulator only. The wording of the answers can differ between versions; then Taglio refuses to go on |
| Galvo heads that take G-code | Delays, frequency and pulse length are variables of a profile that the user writes | Own design | Untested on hardware |
| Layout, icons, shortcuts, wording | Original | Own design | Certain |
| 3D and depth sources | STL and height-map images | Public formats | Tested with generated files |
| SHX fonts | Both known encodings of clockwise arcs are accepted | Public descriptions | Medium: no real font file was available |

## What would unblock the proprietary devices

1. A written protocol description or SDK whose licence allows an independent implementation.
2. A machine for testing, with a person beside it.
3. An adapter that starts as `experimental` and rises to `hardware-verified` per operation, following
   [adapter-contract.md](adapter-contract.md).
