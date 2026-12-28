//! STL meshes and their projection to depth.
use crate::decode::Samples;
use crate::error::alloc;
use crate::par::{Progress, par_rows};
use crate::render::{check_target, render_with};
use crate::{DecodedImage, ImageInfo, RasterError, Result, Shade};
use taglio_document::ModelShape;
use taglio_geometry::{Contour, PathData, Point, Rect};

type P3 = [f64; 3];
#[derive(Debug, Clone, PartialEq, Default)]
pub struct Mesh {
    pub triangles: Vec<[[f32; 3]; 3]>,
}

fn bad(s: impl Into<String>) -> RasterError {
    RasterError::Model(s.into())
}
fn declared(b: &[u8]) -> Option<usize> {
    let c = b.get(80..84)?;
    Some(u32::from_le_bytes([c[0], c[1], c[2], c[3]]) as usize)
}
/// A binary STL whose length matches its count exactly.
fn exact_binary(b: &[u8]) -> bool {
    declared(b).is_some_and(|n| n > 0 && n.checked_mul(50).and_then(|v| v.checked_add(84)) == Some(b.len()))
}
pub fn parse_stl(b: &[u8]) -> Result<Mesh> {
    let mesh = if exact_binary(b) {
        parse_binary(b)?
    } else {
        // Many binary files also begin with "solid", so look for the keyword that must follow.
        let head = b.trim_ascii_start();
        let ascii = head.len() >= 5
            && head[..5].eq_ignore_ascii_case(b"solid")
            && head[..head.len().min(4096)].windows(5).any(|w| w.eq_ignore_ascii_case(b"facet"));
        if ascii { parse_ascii(b)? } else { parse_binary(b)? }
    };
    if mesh.triangles.is_empty() {
        return Err(bad("it contains no triangles"));
    }
    if let Some(i) = mesh.triangles.iter().position(|t| t.iter().flatten().any(|v| !v.is_finite())) {
        return Err(bad(format!("triangle {} has an invalid coordinate", i + 1)));
    }
    Ok(mesh)
}
fn parse_binary(b: &[u8]) -> Result<Mesh> {
    let n = declared(b).ok_or_else(|| bad("the file is too short to be an STL"))?;
    let have = (b.len() - 84) / 50;
    if n > have {
        return Err(bad(format!("it declares {n} triangles but only holds {have}. The file is damaged, incomplete or not an STL")));
    }
    let f = |r: &[u8], i: usize| f32::from_le_bytes([r[i], r[i + 1], r[i + 2], r[i + 3]]);
    let tri = |r: &[u8]| std::array::from_fn(|v| std::array::from_fn(|c| f(r, 12 + v * 12 + c * 4)));
    Ok(Mesh { triangles: b[84..].as_chunks::<50>().0.iter().take(n).map(|r| tri(r)).collect() })
}
fn parse_ascii(b: &[u8]) -> Result<Mesh> {
    let mut out = Mesh::default();
    let mut words = b.split(|c| c.is_ascii_whitespace()).filter(|w| !w.is_empty());
    let mut face: Vec<[f32; 3]> = vec![];
    while let Some(w) = words.next() {
        if w.eq_ignore_ascii_case(b"vertex") {
            let mut v = [0f32; 3];
            for c in &mut v {
                *c =
                    words.next().and_then(|w| std::str::from_utf8(w).ok()).and_then(|w| w.parse().ok()).ok_or_else(|| {
                        bad(format!("vertex {} of facet {} is not three numbers", face.len() + 1, out.triangles.len() + 1))
                    })?;
            }
            face.push(v);
        } else if w.eq_ignore_ascii_case(b"endloop") || w.eq_ignore_ascii_case(b"endfacet") {
            if !face.is_empty() && face.len() < 3 {
                return Err(bad(format!("facet {} has fewer than three vertices", out.triangles.len() + 1)));
            }
            out.triangles.extend((2..face.len()).map(|i| [face[0], face[i - 1], face[i]]));
            face.clear();
        }
    }
    if face.is_empty() { Ok(out) } else { Err(bad("it ends in the middle of a facet")) }
}

/// Rows of the matrix that turns about X, then Y, then Z.
fn rotation(deg: [f64; 3]) -> Result<[P3; 3]> {
    if deg.iter().any(|d| !d.is_finite()) {
        return Err(RasterError::InvalidSetting("the model rotation must be finite".into()));
    }
    let [(sx, cx), (sy, cy), (sz, cz)] = deg.map(|d| d.to_radians().sin_cos());
    Ok([
        [cz * cy, cz * sy * sx - sz * cx, cz * sy * cx + sz * sx],
        [sz * cy, sz * sy * sx + cz * cx, sz * sy * cx - cz * sx],
        [-sy, cy * sx, cy * cx],
    ])
}
struct Placed {
    tris: Vec<[P3; 3]>,
    min: P3,
    max: P3,
}
fn place(mesh: &Mesh, deg: [f64; 3]) -> Result<Placed> {
    let m = rotation(deg)?;
    let turn = |v: [f32; 3]| m.map(|r| r[0] * f64::from(v[0]) + r[1] * f64::from(v[1]) + r[2] * f64::from(v[2]));
    let tris: Vec<[P3; 3]> = mesh.triangles.iter().map(|t| t.map(turn)).collect();
    let (mut min, mut max) = ([f64::INFINITY; 3], [f64::NEG_INFINITY; 3]);
    for v in tris.iter().flatten() {
        for i in 0..3 {
            min[i] = min[i].min(v[i]);
            max[i] = max[i].max(v[i]);
        }
    }
    if !(max[0] - min[0] > 0.0 && max[1] - min[1] > 0.0) {
        return Err(bad("seen from above it has no area. Rotate it"));
    }
    Ok(Placed { tris, min, max })
}

const BAND: usize = 32;
/// Height field of the mesh stretched over the whole grid: white is the top, uncovered cells are transparent.
fn height_field(mesh: &Mesh, deg: [f64; 3], cols: usize, rows: usize, p: &mut Progress<'_>) -> Result<DecodedImage> {
    let mut pl = place(mesh, deg)?;
    let size = |i: usize| pl.max[i] - pl.min[i];
    let scale = [cols as f64 / size(0), rows as f64 / size(1), if size(2) > 0.0 { 1.0 / size(2) } else { 0.0 }];
    let flat = scale[2] == 0.0;
    let mut bands = vec![vec![]; rows.div_ceil(BAND)];
    for (i, t) in pl.tris.iter_mut().enumerate() {
        for v in t.iter_mut() {
            for k in 0..3 {
                v[k] = (v[k] - pl.min[k]) * scale[k];
            }
            // Image rows run from the top.
            v[1] = rows as f64 - v[1];
        }
        let lo = t.iter().fold(f64::INFINITY, |a, v| a.min(v[1]));
        let hi = t.iter().fold(0f64, |a, v| a.max(v[1]));
        let last = bands.len() - 1;
        bands[(lo.max(0.0) as usize / BAND).min(last)..=(hi as usize / BAND).min(last)].iter_mut().for_each(|b| b.push(i as u32));
    }
    let mut z = Vec::new();
    z.try_reserve_exact(cols * rows).map_err(|_| RasterError::OutOfMemory(cols * rows * 4))?;
    z.resize(cols * rows, -1f32);
    par_rows(&mut z, cols, BAND, p, |y0, out, _| {
        let n = out.len() / cols;
        bands[y0 / BAND].iter().for_each(|i| fill(&pl.tris[*i as usize], y0, n, cols, out));
    })?;
    let mut luma = alloc::<u16>(z.len())?;
    let mut alpha = alloc::<u8>(z.len())?;
    for ((l, a), z) in luma.iter_mut().zip(&mut alpha).zip(&z) {
        if *z >= 0.0 {
            *a = 255;
            *l = if flat { 65535 } else { (z * 65535.0).round() as u16 };
        }
    }
    let info = ImageInfo {
        width: cols as u32,
        height: rows as u32,
        format: "STL".into(),
        bits_per_channel: 16,
        has_alpha: true,
        dpi: None,
        frames: 1,
        notes: vec![],
    };
    Ok(DecodedImage { info, luma: Samples::U16(luma), alpha: Some(alpha) })
}
/// Writes the highest z at each cell centre inside the triangle.
fn fill(t: &[P3; 3], y0: usize, n: usize, cols: usize, out: &mut [f32]) {
    let [a, b, c] = *t;
    let det = (b[0] - a[0]) * (c[1] - a[1]) - (c[0] - a[0]) * (b[1] - a[1]);
    if det.abs() < 1e-12 {
        return; // vertical face
    }
    let zx = ((b[2] - a[2]) * (c[1] - a[1]) - (c[2] - a[2]) * (b[1] - a[1])) / det;
    let zy = ((c[2] - a[2]) * (b[0] - a[0]) - (b[2] - a[2]) * (c[0] - a[0])) / det;
    let (lo, hi) = (a[1].min(b[1]).min(c[1]), a[1].max(b[1]).max(c[1]));
    let (zlo, zhi) = (a[2].min(b[2]).min(c[2]), a[2].max(b[2]).max(c[2]));
    let first = ((lo - 0.5 - 1e-9).ceil().max(0.0) as usize).max(y0);
    for row in first..y0 + n {
        let y = row as f64 + 0.5;
        if y > hi + 1e-9 {
            break;
        }
        let (mut x0, mut x1) = (f64::INFINITY, f64::NEG_INFINITY);
        for (p, q) in [(a, b), (b, c), (c, a)] {
            let (p, q) = if p[1] <= q[1] { (p, q) } else { (q, p) };
            if y < p[1] - 1e-9 || y > q[1] + 1e-9 {
                continue;
            }
            let h = q[1] - p[1];
            let xs = if h < 1e-9 { [p[0], q[0]] } else { [p[0] + (q[0] - p[0]) * ((y - p[1]) / h).clamp(0.0, 1.0); 2] };
            x0 = x0.min(xs[0]).min(xs[1]);
            x1 = x1.max(xs[0]).max(xs[1]);
        }
        let from = (x0 - 0.5 - 1e-9).ceil().max(0.0);
        let to = (x1 - 0.5 + 1e-9).floor().min(cols as f64 - 1.0);
        if from > to {
            continue;
        }
        for (x, o) in out[(row - y0) * cols..][..cols].iter_mut().enumerate().take(to as usize + 1).skip(from as usize) {
            let z = (a[2] + (x as f64 + 0.5 - a[0]) * zx + (y - a[1]) * zy).clamp(zlo, zhi) as f32;
            *o = o.max(z);
        }
    }
}

fn is_mesh(b: &[u8]) -> bool {
    exact_binary(b) || image::guess_format(b).is_err()
}
pub(crate) fn render_model_with(bytes: &[u8], m: &ModelShape, cols: usize, rows: usize, p: &mut Progress<'_>) -> Result<Shade> {
    check_target(cols, rows, m.width, m.height)?;
    if cols > u32::MAX as usize || rows > u32::MAX as usize {
        return Err(RasterError::TargetTooLarge { cols, rows });
    }
    p.tick(0.0)?;
    let img = if is_mesh(bytes) {
        match parse_stl(bytes) {
            Ok(mesh) => height_field(&mesh, m.rotation, cols, rows, &mut p.stage(0.1, 0.5))?,
            // TGA files have no signature.
            Err(e) => crate::decode(bytes).map_err(|_| e)?,
        }
    } else {
        crate::decode(bytes)?
    };
    render_with(&img, &m.settings, (m.width, m.height), cols, rows, &mut p.stage(0.5, 1.0))
}

/// Top view of the mesh in the shape's local coordinates: open, silhouette and sharp edges (over 30 degrees).
/// Beyond `max_edges` the longest are kept. A height-map image gives its outline.
pub fn mesh_wireframe(bytes: &[u8], m: &ModelShape, max_edges: usize) -> Result<PathData> {
    check_target(1, 1, m.width, m.height)?;
    let frame = Rect::new(-m.width / 2.0, -m.height / 2.0, m.width / 2.0, m.height / 2.0);
    if !is_mesh(bytes) {
        return Ok(PathData::rect(frame, 0.0));
    }
    let mesh = parse_stl(bytes)?;
    let pl = place(&mesh, m.rotation)?;
    let normal = |t: &[P3; 3]| {
        let d = |i: usize, k: usize| t[i][k] - t[0][k];
        let n = [d(1, 1) * d(2, 2) - d(1, 2) * d(2, 1), d(1, 2) * d(2, 0) - d(1, 0) * d(2, 2), d(1, 0) * d(2, 1) - d(1, 1) * d(2, 0)];
        let l = n.iter().map(|v| v * v).sum::<f64>().sqrt();
        if l > 0.0 { n.map(|v| v / l) } else { [0.0; 3] }
    };
    // STL has no topology: equal coordinates mean the same vertex. `+ 0.0` turns -0 into 0.
    let key = |v: [f32; 3]| v.map(|c| (c + 0.0).to_bits());
    let mut edges = Vec::with_capacity(mesh.triangles.len() * 3);
    for (i, t) in mesh.triangles.iter().enumerate() {
        for k in 0..3 {
            let (a, b) = (key(t[k]), key(t[(k + 1) % 3]));
            if a != b {
                edges.push((a.min(b), a.max(b), i as u32, if a < b { k as u8 } else { k as u8 + 3 }));
            }
        }
    }
    edges.sort_unstable();
    let map = |v: P3| {
        Point::new(
            frame.x0 + (v[0] - pl.min[0]) / (pl.max[0] - pl.min[0]) * m.width,
            frame.y0 + (v[1] - pl.min[1]) / (pl.max[1] - pl.min[1]) * m.height,
        )
    };
    let sharp = 30f64.to_radians().cos();
    let mut lines: Vec<(Point, Point)> = vec![];
    for same in edges.chunk_by(|a, b| a.0 == b.0 && a.1 == b.1) {
        let feature = match same {
            [a, b] => {
                let (n, o) = (normal(&pl.tris[a.2 as usize]), normal(&pl.tris[b.2 as usize]));
                (n[2] > 1e-9) != (o[2] > 1e-9) || n.iter().zip(&o).map(|(a, b)| a * b).sum::<f64>() < sharp
            }
            _ => true,
        };
        if feature {
            let (t, k) = (&pl.tris[same[0].2 as usize], same[0].3 as usize % 3);
            let (a, b) = (map(t[k]), map(t[(k + 1) % 3]));
            if a.distance(b) > 1e-6 {
                lines.push(if (a.x, a.y) <= (b.x, b.y) { (a, b) } else { (b, a) });
            }
        }
    }
    // Top and bottom edges often coincide in this view.
    let q = |l: &(Point, Point)| [l.0.x, l.0.y, l.1.x, l.1.y].map(|v| (v * 1e4).round() as i64);
    lines.sort_by_key(q);
    lines.dedup_by_key(|l| q(l));
    if lines.len() > max_edges {
        lines.sort_by(|a, b| b.0.distance(b.1).total_cmp(&a.0.distance(a.1)));
        lines.truncate(max_edges);
    }
    Ok(PathData { contours: lines.into_iter().map(|(a, b)| Contour::from_points([a, b], false)).collect() })
}
