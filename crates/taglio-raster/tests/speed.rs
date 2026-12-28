//! `cargo test --release -p taglio-raster --test speed -- --ignored --nocapture`
mod common;
use common::*;
use std::time::Instant;
use taglio_document::{Dither, ImageSettings, ModelShape, ResourceId};
use taglio_raster::*;

fn time<T>(what: &str, f: impl FnOnce() -> T) -> T {
    let t = Instant::now();
    let r = f();
    println!("{what}: {:.2?}", t.elapsed());
    r
}
#[test]
#[ignore = "timing"]
fn timings() {
    let b =
        gray(4000, 4000, |x, y| (127.5 + 127.0 * (x as f32 / 90.0).sin() * (y as f32 / 130.0).cos()) as u8 ^ ((x * 31 + y * 17) % 7) as u8);
    let img = time("decode 4000x4000 PNG", || decode(&b).unwrap());
    for d in [
        Dither::Threshold,
        Dither::Ordered,
        Dither::Halftone,
        Dither::FloydSteinberg,
        Dither::Jarvis,
        Dither::Stucki,
        Dither::Atkinson,
        Dither::Grayscale,
    ] {
        time(&format!("{d:?} to 5000x5000"), || render_decoded(&img, &with(d), 500.0, 500.0, 5000, 5000, &mut yes).unwrap());
    }
    let s = ImageSettings { sharpen: 100.0, sharpen_radius: 2.0, ..Default::default() };
    time("whole file, sharpen + Floyd-Steinberg to 5000x5000", || render_bitmap(&b, &s, 500.0, 500.0, 5000, 5000, &mut yes).unwrap());
    let g = img.to_gray(&ImageSettings::default()).unwrap();
    let t = time("trace 4000x4000", || trace(&g, &TraceSettings::default(), 400.0, 400.0, &mut yes).unwrap());
    println!("  {} contours, {} nodes", t.contours.len(), t.node_count());
    let t = time("centre lines 4000x4000", || trace_centerline(&g, &TraceSettings::default(), 400.0, 400.0, &mut yes).unwrap());
    println!("  {} contours, {} nodes", t.contours.len(), t.node_count());
    let n = 700;
    let z = |x: usize, y: usize| [x as f32, y as f32, 20.0 * (x as f32 / 50.0).sin() * (y as f32 / 70.0).cos()];
    let mesh: Vec<_> = (0..n * n)
        .flat_map(|i| {
            let (x, y) = (i % n, i / n);
            quad(z(x, y), z(x + 1, y), z(x + 1, y + 1), z(x, y + 1))
        })
        .collect();
    let stl = stl_binary(&mesh);
    let m = ModelShape {
        source: ResourceId::new(),
        width: 100.0,
        height: 100.0,
        settings: with(Dither::Grayscale),
        rotation: [0.0; 3],
        show_wireframe: false,
    };
    time("980k triangles to 5000x5000", || render_model(&stl, &m, 5000, 5000, &mut yes).unwrap());
    time("wireframe of 980k triangles", || mesh_wireframe(&stl, &m, 20_000).unwrap());
}
