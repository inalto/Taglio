//! Tests of the public interface. Fixtures are original files in `tests/fixtures` or made here.
mod dxf;
mod native;
mod others;
mod pdf;
mod robust;
mod svg;

use std::collections::BTreeSet;
use std::io::Cursor;
use std::path::PathBuf;
use std::sync::Arc;
use taglio_document::resolve::{NoOutlines, OutlineProvider, Resolver, VariableContext};
use taglio_document::*;
use taglio_geometry::{Affine, Contour, PathData, Point, Rect, Segment};
use taglio_io::{ExportOptions, Exported, ImportOptions, Imported, translator};

pub fn go(_: f64) -> bool {
    true
}
pub fn fixture(name: &str) -> Vec<u8> {
    std::fs::read(PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures").join(name)).unwrap()
}
pub fn import(name: &str, bytes: &[u8]) -> Imported {
    taglio_io::import_bytes(bytes, &options(name), &mut go).unwrap()
}
pub fn options(name: &str) -> ImportOptions {
    ImportOptions { file_name: Some(name.into()), system_fonts: false, ..Default::default() }
}
pub fn export(id: &str, p: &Project) -> Exported {
    let r = Resolver::new(&Boxes, p, "");
    translator(id).unwrap().export(p, &r, &ExportOptions::default(), &mut go).unwrap()
}
/// Stand-in for the text engine: one rectangle per letter.
pub struct Boxes;
impl OutlineProvider for Boxes {
    fn text(&self, t: &TextShape, _: &VariableContext) -> std::result::Result<PathData, String> {
        if t.font == "missing" {
            return Err("the font 'missing' is not installed".into());
        }
        let boxes = (0..t.text.chars().count()).map(|i| PathData::rect(Rect::new(i as f64 * 5., 0., i as f64 * 5. + 4., t.height), 0.));
        Ok(PathData { contours: boxes.flat_map(|p| p.contours).collect() })
    }
    fn barcode(&self, b: &BarcodeShape, _: &VariableContext) -> std::result::Result<PathData, String> {
        Ok(PathData::rect(Rect::new(0., 0., b.width, b.height), 0.))
    }
}
/// Leaves of a project in workspace coordinates: kind, colour, path.
pub fn leaves(p: &Project) -> Vec<(ProcessMode, [u8; 3], PathData)> {
    let r = Resolver::new(&NoOutlines, p, "");
    let mut v = vec![];
    for s in &p.shapes {
        r.visit(s, Affine::IDENTITY, &r.vars, &mut |l| {
            if let Ok(o) = r.outline(l.shape, &l.vars) {
                let op = p.operation(l.shape.operation.unwrap()).unwrap();
                v.push((op.layers[0].mode, op.color, o.transformed(l.transform)));
            }
        });
    }
    v
}
/// Largest distance between the two sets of lines, in both directions.
pub fn deviation(a: &PathData, b: &PathData) -> f64 {
    let one = |a: &PathData, b: &PathData| {
        let pts = a.contours.iter().flat_map(|c| c.segments().flat_map(|(p, s, q)| (0..=12).map(move |i| s.eval(p, q, i as f64 / 12.))));
        pts.map(|p| b.nearest(p).map_or(f64::INFINITY, |n| n.4)).fold(0., f64::max)
    };
    one(a, b).max(one(b, a))
}
pub fn merged(v: &[(ProcessMode, [u8; 3], PathData)], f: impl Fn(&(ProcessMode, [u8; 3], PathData)) -> bool) -> PathData {
    PathData { contours: v.iter().filter(|x| f(x)).flat_map(|x| x.2.contours.clone()).collect() }
}
pub fn colors(v: &[(ProcessMode, [u8; 3], PathData)]) -> BTreeSet<[u8; 3]> {
    v.iter().map(|x| x.1).collect()
}
pub fn png(w: u32, h: u32) -> Vec<u8> {
    let i = image::RgbImage::from_fn(w, h, |x, y| image::Rgb([(x * 40) as u8, (y * 60) as u8, 200]));
    encode(&i.into(), image::ImageFormat::Png)
}
pub fn encode(i: &image::DynamicImage, f: image::ImageFormat) -> Vec<u8> {
    let mut v = vec![];
    i.write_to(&mut Cursor::new(&mut v), f).unwrap();
    v
}
pub const RED: [u8; 3] = [214, 48, 49];
pub const GREEN: [u8; 3] = [22, 138, 86];

/// Lines, arcs, cubics, groups, an ellipse, text and optionally an image.
pub fn sample(with_image: bool) -> Project {
    let mut p = Project::new(300., 200.);
    p.name = "Sample <1> & more".into();
    p.operations.clear();
    let mut cut = Operation::new(1, ProcessMode::Line);
    cut.color = RED;
    cut.name = "Cut: outside".into();
    let mut fill = Operation::new(3, ProcessMode::Fill);
    fill.color = GREEN;
    let (cut_id, fill_id) = (cut.id, fill.id);
    p.operations.extend([cut, fill]);
    let mut c = Contour { closed: true, ..Default::default() };
    c.push((10., 10.).into(), Segment::Line);
    c.push((60., 10.).into(), Segment::Arc { bulge: 0.7 });
    c.push((60., 40.).into(), Segment::Arc { bulge: -1.8 });
    c.push((30., 50.).into(), Segment::Cubic { c1: (20., 70.).into(), c2: (0., 30.).into() });
    let free = Shape { name: "free".into(), ..Shape::path(PathData { contours: vec![c] }, Some(cut_id)) };
    let mut round = Shape::new(ShapeKind::Rect { width: 40., height: 25., radius: 4. }, Some(fill_id)).at(120., 60.);
    round.transform *= Affine::rotate(0.35);
    let circle = Shape::new(ShapeKind::Ellipse { rx: 90., ry: 90. }, Some(cut_id)).at(150., 100.);
    let oval = Shape::new(ShapeKind::Ellipse { rx: 30., ry: 12. }, Some(fill_id)).at(200., 40.);
    let open = Shape::path(
        PathData { contours: vec![Contour::from_points([(5., 150.), (50., 180.), (90., 150.)].map(Point::from), false)] },
        Some(cut_id),
    );
    let mut group = Shape::new(ShapeKind::Group { children: vec![Arc::new(circle), Arc::new(oval)] }, None);
    group.transform = Affine::translate((3., -2.));
    group.name = "parts".into();
    let text = Shape::new(ShapeKind::Text(TextShape { text: "Hi".into(), ..Default::default() }), Some(fill_id)).at(100., 150.);
    p.shapes = [free, round, group, open, text].into_iter().map(Arc::new).collect();
    if with_image {
        let mut img = Operation::new(0, ProcessMode::Image);
        img.name = "Photo".into();
        let id = p.add_resource(Resource::new("dots.png", None, png(6, 4)));
        let mut s = Shape::new(
            ShapeKind::Bitmap(BitmapShape { image: id, width: 30., height: 20., settings: Default::default(), mask: None, crop: None }),
            Some(img.id),
        );
        s.transform = Affine::translate((240., 150.)) * Affine::rotate(0.5);
        p.operations.push(img);
        p.shapes.push(Arc::new(s));
    }
    p
}
/// What an exporter should have written: the sample's leaves with text as outlines.
pub fn expected(p: &Project) -> Vec<(ProcessMode, [u8; 3], PathData)> {
    let r = Resolver::new(&Boxes, p, "");
    let mut v = vec![];
    for s in &p.shapes {
        r.visit(s, Affine::IDENTITY, &r.vars, &mut |l| {
            let op = p.operation(l.shape.operation.unwrap()).unwrap();
            v.push((op.layers[0].mode, op.color, r.outline(l.shape, &l.vars).unwrap().transformed(l.transform)));
        });
    }
    v
}
/// Compare a re-imported project with the original, colour by colour and mode by mode.
pub fn assert_round_trip(original: &Project, back: &Imported, modes: bool, tol: f64) {
    let (a, b) = (expected(original), leaves(&back.project));
    for mode in [ProcessMode::Line, ProcessMode::Fill, ProcessMode::Image] {
        for color in [RED, GREEN] {
            let f = |x: &(ProcessMode, [u8; 3], PathData)| x.1 == color && (!modes || x.0 == mode);
            let (x, y) = (merged(&a, f), merged(&b, f));
            assert_eq!(x.is_empty(), y.is_empty(), "{mode:?} {color:?}\n{:?}", back.report);
            if !x.is_empty() {
                let d = deviation(&x, &y);
                assert!(d < tol, "{mode:?} {color:?}: {d}");
                assert_eq!(x.open_count(), y.open_count());
                assert_eq!(x.contours.len(), y.contours.len());
            }
        }
    }
}
pub fn has(warnings: &[String], what: &str) -> bool {
    warnings.iter().any(|w| w.contains(what))
}
#[track_caller]
pub fn near(a: f64, b: f64, tol: f64) {
    assert!((a - b).abs() <= tol, "{a} is not {b}");
}
#[track_caller]
pub fn near_rect(r: Option<Rect>, e: (f64, f64, f64, f64), tol: f64) {
    let r = r.unwrap();
    assert!(
        (r.x0 - e.0).abs() < tol && (r.y0 - e.1).abs() < tol && (r.x1 - e.2).abs() < tol && (r.y1 - e.3).abs() < tol,
        "{r:?} is not {e:?}"
    );
}
/// Shape by name anywhere in the project, with its bounds in the workspace.
pub fn named(p: &Project, name: &str) -> (Shape, Rect) {
    let mut found = None;
    for s in &p.shapes {
        s.walk(&mut |s| {
            if s.name == name {
                found = Some(s.clone());
            }
        });
    }
    let s = found.unwrap_or_else(|| panic!("no shape named {name}"));
    let b = Resolver::new(&NoOutlines, p, "").bounds(&s).unwrap();
    (s, b)
}
