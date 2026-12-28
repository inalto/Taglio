# Module contracts

Public functions other crates rely on. Each crate may expose more.

## taglio-raster
- `Shade { width: usize, height: usize, data: Vec<u8> }`: 255 = full burn, 0 = none, row 0 is the BOTTOM row.
- `render_bitmap(bytes: &[u8], s: &ImageSettings, width_mm: f64, height_mm: f64, cols: usize, rows: usize, progress) -> Result<Shade, RasterError>`:
  decode, apply EXIF orientation, tone, sharpen, resample to cols x rows, then dither per `s.dither`
  (`Grayscale`/`DepthSlices` stay continuous). Transparent pixels burn nothing.
- `render_model(bytes: &[u8], m: &ModelShape, cols, rows, progress) -> Result<Shade, RasterError>`: STL (ASCII/binary) or height-map image; 255 = deepest.
- `slice_pass(&Shade, pass: u32, passes: u32) -> Shade` for `DepthSlices`.
- `trace(gray image, &TraceSettings, progress) -> Result<PathData, RasterError>`, `rasterize_path(...)`, `encode_png(...)`.

## taglio-text
- `TextEngine: OutlineProvider` (Send + Sync), `TextEngine::system()`, `TextEngine::empty()`, `add_font_bytes`, `add_shx`, `families()`, `diagnose(&TextShape)`.
- `variables::resolve(text, &VariableContext, shape_offset) -> Result<String, VariableError>`.

## taglio-io
- `native::{save, load}` for `.taglio`, `registry()` of translators with capabilities,
  `import(path_or_bytes, options, progress) -> Result<Imported { project fragment, report }, IoError>`, `export(...)`.

## taglio-device
- `registry()` of adapters; `gcode::encode(&ToolpathPlan, &DeviceProfile, &GcodeProfile) -> Result<ControllerJob, EncodeError>`;
  `session::Session` driving any `Transport`; `sim::Simulator` implementing `Transport`.

## taglio-camera, taglio-production, taglio-library
- Pure libraries; see their crate docs.
