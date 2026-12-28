# Changelog

## 0.2.0 (2026-12-28)

- Updates: Taglio looks for a new version once a day and installs it after you confirm. Updates are signed; nothing is
  installed while a machine is connected. Can be switched off under Settings > Updates.
- Version 0.1.0 cannot update itself: install this version by hand once.

## 0.1.0 (2026-12-28)

First version. See [docs/requirements-matrix.md](docs/requirements-matrix.md) for what works, what is partial and what is
not available, and [docs/milestones.md](docs/milestones.md) for how it was checked.

- Vector editor with nodes, Boolean operations, arrays, nesting, warps, text, codes and pictures.
- Operations with several processing steps, material library, test patterns.
- Planner with ordering, kerf, tabs, leads, fills, pictures, time estimate, and an animated preview.
- G-code for GRBL, GRBL-M3, FluidNC, Marlin, Smoothieware, LinuxCNC and own profiles; machine control with a safety check
  before every start; simulator.
- Import of SVG, DXF, PDF/AI, HPGL, G-code and pictures; export of SVG, DXF, PDF/AI and HPGL.
- Camera calibration and alignment, print and cut, rotary, repeated jobs with serial numbers.
- Shaping for Arabic, Indic and other joined scripts in texts, in both directions.
- Rotary in steps on the Z axis with cylinder correction, and a view of the artwork on the object.
- Guided correction of the lens field for galvo heads that take G-code; delays, frequency and pulse length in G-code profiles.
- Jobs on the memory card of Marlin boards; sign-in for HTTP connections.
- SVG text in a font that is not installed is imported with another font instead of being left out.
- Extension for Inkscape; untested macro for CorelDRAW; `taglio --send FILE` for other programs.
- English and Italian; 30 more languages for menus and common words. No translation was reviewed by a native speaker.

Known limits: nothing was tried on a real machine or camera. Proprietary controllers and file formats are not supported.
