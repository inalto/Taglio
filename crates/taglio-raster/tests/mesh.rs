mod common;
use common::*;
use proptest::prelude::*;
use taglio_document::{Dither, ModelShape, ResourceId};
use taglio_raster::*;

fn model(w: f64, h: f64) -> ModelShape {
    ModelShape {
        source: ResourceId::new(),
        width: w,
        height: h,
        settings: with(Dither::Grayscale),
        rotation: [0.0; 3],
        show_wireframe: true,
    }
}
/// A 40 x 20 x 4 base with a 10 x 10 x 4 block on its left half.
fn steps() -> Vec<[[f32; 3]; 3]> {
    let mut t = cuboid([0.0, 0.0, 0.0], [40.0, 20.0, 4.0]);
    t.extend(cuboid([5.0, 5.0, 4.0], [15.0, 15.0, 8.0]));
    t
}

#[test]
fn both_encodings_agree() {
    let (a, b) = (parse_stl(&stl_ascii(&steps())).unwrap(), parse_stl(&stl_binary(&steps())).unwrap());
    assert_eq!(a, b);
    assert_eq!(a.triangles, steps());
}
#[test]
fn depth_projection() {
    for bytes in [stl_ascii(&steps()), stl_binary(&steps())] {
        let s = render_model(&bytes, &model(40.0, 20.0), 80, 40, &mut yes).unwrap();
        assert_eq!((s.get(20, 20), s.get(60, 20), s.get(0, 0), s.get(79, 39)), (0, 127, 127, 127));
        assert_eq!(s.data.iter().filter(|v| **v == 0).count(), 400);
    }
}
#[test]
fn slope_is_linear_and_holes_do_not_burn() {
    let t = quad([0.0, 0.0, 0.0], [10.0, 0.0, 10.0], [10.0, 10.0, 10.0], [0.0, 10.0, 0.0]);
    let s = render_model(&stl_binary(&t), &model(10.0, 10.0), 100, 100, &mut yes).unwrap();
    for x in 0..100 {
        let want = 255.0 * (1.0 - (x as f64 + 0.5) / 100.0);
        assert!((0..100).all(|y| (f64::from(s.get(x, y)) - want).abs() <= 0.51), "{x}");
    }
    let s = render_model(&stl_binary(&t[..1]), &model(10.0, 10.0), 100, 100, &mut yes).unwrap();
    assert_eq!((s.get(5, 95), s.get(95, 5)), (0, 11));
}
#[test]
fn rotation_turns_the_mesh() {
    // Standing on its side the 8 mm height becomes the depth of the picture.
    let mut m = model(40.0, 8.0);
    m.rotation = [90.0, 0.0, 0.0];
    let s = render_model(&stl_binary(&steps()), &m, 80, 16, &mut yes).unwrap();
    // The top of the mesh now points down. The block starts 5 of 20 mm below the base's side; beside it there is nothing.
    assert_eq!((s.get(20, 12), s.get(20, 2), s.get(60, 2)), (0, 64, 0));
    m.rotation = [f64::NAN, 0.0, 0.0];
    assert!(render_model(&stl_binary(&steps()), &m, 8, 8, &mut yes).is_err());
}
#[test]
fn height_map_image() {
    let b = gray(4, 1, |x, _| (x * 85) as u8);
    let s = render_model(&b, &model(4.0, 1.0), 4, 1, &mut yes).unwrap();
    assert_eq!(s.data, [255, 170, 85, 0]);
}
#[test]
fn wireframe_shows_feature_edges() {
    let w = mesh_wireframe(&stl_binary(&steps()), &model(80.0, 40.0), 1000).unwrap();
    assert_eq!(w.contours.len(), 8, "two rectangles, diagonals and hidden duplicates left out");
    let b = w.bounds().unwrap();
    assert_eq!((b.x0, b.y0, b.x1, b.y1), (-40.0, -20.0, 40.0, 20.0));
    let w = mesh_wireframe(&stl_binary(&steps()), &model(80.0, 40.0), 2).unwrap();
    assert!(w.contours.len() == 2 && (w.length() - 160.0).abs() < 1e-9);
}
#[test]
fn malformed_models_are_reported() {
    let e = |b: &[u8]| parse_stl(b).unwrap_err().to_string();
    let mut huge = vec![0u8; 184];
    huge[80..84].copy_from_slice(&u32::MAX.to_le_bytes());
    assert!(e(&huge).contains("declares 4294967295 triangles but only holds 2"));
    assert!(e(b"").contains("too short"));
    assert!(e(b"solid x\nfacet outer loop vertex 1 2 oops").contains("not three numbers"));
    assert!(e(b"solid x\nfacet outer loop vertex 1 2 3 vertex 1 2 4").contains("middle of a facet"));
    let mut t = steps();
    t[3][1][2] = f32::NAN;
    assert!(e(&stl_binary(&t)).contains("triangle 4"));
    let wall = quad([0.0, 0.0, 0.0], [1.0, 0.0, 0.0], [1.0, 0.0, 1.0], [0.0, 0.0, 1.0]);
    assert!(render_model(&stl_binary(&wall), &model(1.0, 1.0), 5, 5, &mut yes).unwrap_err().to_string().contains("no area"));
    assert_eq!(render_model(&stl_binary(&steps()), &model(1.0, 1.0), 500, 500, &mut |_| false), Err(RasterError::Cancelled));
}
proptest! {
    #[test]
    fn damaged_models_never_panic(seed in any::<u32>(), ascii in any::<bool>()) {
        let mut b = if ascii { stl_ascii(&steps()) } else { stl_binary(&steps()) };
        let mut r = noise(seed);
        for _ in 0..r() % 8 { let i = r() as usize % b.len(); b[i] = r() as u8; }
        if r().is_multiple_of(3) { b.truncate(r() as usize % b.len()); }
        let _ = render_model(&b, &model(10.0, 10.0), 23, 40, &mut yes);
        let _ = mesh_wireframe(&b, &model(10.0, 10.0), 50);
    }
}
