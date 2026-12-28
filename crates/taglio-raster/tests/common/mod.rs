#![allow(dead_code)]
use image::{DynamicImage, ImageFormat};
use std::io::Cursor;
use taglio_document::{Dither, ImageSettings};

pub fn yes(_: f64) -> bool {
    true
}
pub fn encode(img: &DynamicImage, f: ImageFormat) -> Vec<u8> {
    let mut c = Cursor::new(vec![]);
    img.write_to(&mut c, f).unwrap();
    c.into_inner()
}
pub fn gray(w: u32, h: u32, f: impl Fn(u32, u32) -> u8) -> Vec<u8> {
    encode(&DynamicImage::ImageLuma8(image::GrayImage::from_fn(w, h, |x, y| image::Luma([f(x, y)]))), ImageFormat::Png)
}
pub fn with(d: Dither) -> ImageSettings {
    ImageSettings { dither: d, ..Default::default() }
}
/// Small deterministic generator for test noise.
pub fn noise(seed: u32) -> impl FnMut() -> u32 {
    let mut s = seed | 1;
    move || {
        s ^= s << 13;
        s ^= s >> 17;
        s ^= s << 5;
        s
    }
}
pub fn stl_binary(t: &[[[f32; 3]; 3]]) -> Vec<u8> {
    let mut b = vec![b' '; 80];
    b[..5].copy_from_slice(b"solid"); // as many real exporters do
    b.extend((t.len() as u32).to_le_bytes());
    for t in t {
        b.extend([0u8; 12]);
        t.iter().flatten().for_each(|v| b.extend(v.to_le_bytes()));
        b.extend([0u8; 2]);
    }
    b
}
pub fn stl_ascii(t: &[[[f32; 3]; 3]]) -> Vec<u8> {
    let mut s = String::from("solid test\n");
    for t in t {
        s += "facet normal 0 0 0\n outer loop\n";
        t.iter().for_each(|v| s += &format!("  vertex {:e} {} {}\n", v[0], v[1], v[2]));
        s += " endloop\nendfacet\n";
    }
    (s + "endsolid test\n").into_bytes()
}
pub fn quad(a: [f32; 3], b: [f32; 3], c: [f32; 3], d: [f32; 3]) -> [[[f32; 3]; 3]; 2] {
    [[a, b, c], [a, c, d]]
}
pub fn cuboid(lo: [f32; 3], hi: [f32; 3]) -> Vec<[[f32; 3]; 3]> {
    let p =
        |i: usize| [if i & 1 == 0 { lo[0] } else { hi[0] }, if i & 2 == 0 { lo[1] } else { hi[1] }, if i & 4 == 0 { lo[2] } else { hi[2] }];
    [[0, 2, 3, 1], [4, 5, 7, 6], [0, 1, 5, 4], [2, 6, 7, 3], [0, 4, 6, 2], [1, 3, 7, 5]]
        .iter()
        .flat_map(|f| quad(p(f[0]), p(f[1]), p(f[2]), p(f[3])))
        .collect()
}
