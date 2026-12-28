//! Damaged input may give an error or a partial result, never a panic or a hang.
use crate::*;
use taglio_io::IoError;

fn corpus() -> Vec<(&'static str, Vec<u8>)> {
    let p = sample(true);
    let mut v = vec![
        ("a.svg", fixture("shapes.svg")),
        ("a.dxf", fixture("drawing.dxf")),
        ("a.plt", fixture("plot.plt")),
        ("a.nc", fixture("program.nc")),
    ];
    for (n, id) in [("b.svg", "svg"), ("b.pdf", "pdf"), ("b.ai", "ai"), ("b.dxf", "dxf"), ("b.taglio", "taglio")] {
        v.push((n, export(id, &p).bytes));
    }
    // Plain page content, so that damage reaches the drawing commands and not only the unpacker.
    let mut d = lopdf::Document::load_mem(&export("pdf", &p).bytes).unwrap();
    d.decompress();
    let mut plain = vec![];
    d.save_to(&mut plain).unwrap();
    v.push(("d.pdf", plain));
    let i = image::load_from_memory(&png(9, 7)).unwrap();
    use image::ImageFormat as F;
    for (n, f) in [
        ("c.png", F::Png),
        ("c.jpg", F::Jpeg),
        ("c.bmp", F::Bmp),
        ("c.tif", F::Tiff),
        ("c.tga", F::Tga),
        ("c.gif", F::Gif),
        ("c.webp", F::WebP),
    ] {
        v.push((n, encode(&i, f)));
    }
    let mut binary = vec![];
    ::dxf::Drawing::load(&mut Cursor::new(fixture("drawing.dxf"))).unwrap().save_binary(&mut binary).unwrap();
    v.push(("c.dxf", binary));
    v
}
fn try_all(name: &str, b: &[u8]) {
    // The result does not matter, only that there is one.
    let _ = taglio_io::import_bytes(b, &options(name), &mut go);
}
#[test]
fn truncated_files() {
    for (n, b) in corpus() {
        assert!(taglio_io::import_bytes(&b, &options(n), &mut go).is_ok(), "{n} is valid as it is");
        let step = (b.len() / 150).max(1);
        for k in (0..b.len()).step_by(step) {
            try_all(n, &b[..k]);
        }
    }
}
#[test]
fn flipped_bytes() {
    let mut x = 0x2545_F491_4F6C_DD1Du64;
    let mut rng = move || {
        x ^= x << 13;
        x ^= x >> 7;
        x ^= x << 17;
        x as usize
    };
    // More rounds on request, for example TAGLIO_FUZZ_ROUNDS=20000.
    let rounds = std::env::var("TAGLIO_FUZZ_ROUNDS").ok().and_then(|v| v.parse().ok()).unwrap_or(200);
    for (n, b) in corpus() {
        for round in 0..rounds {
            let mut c = b.clone();
            for _ in 0..1 + round % 4 {
                let i = rng() % c.len();
                c[i] = if round % 2 == 0 { rng() as u8 } else { c[i] ^ 1 << (rng() % 8) };
            }
            try_all(n, &c);
        }
    }
}
#[test]
fn swapped_numbers_in_text_formats() {
    for (n, b) in corpus().into_iter().filter(|c| std::str::from_utf8(&c.1).is_ok()) {
        let s = String::from_utf8(b).unwrap();
        for (from, to) in [
            ("1", "1e308"),
            ("2", "-99999999999999999999"),
            ("0", "nan"),
            ("4", ""),
            ("3", "0"),
            ("5", "\u{1F600}"),
            ("\n", ""),
            (".", ".."),
        ] {
            try_all(n, s.replace(from, to).as_bytes());
            for at in s.match_indices(from).map(|m| m.0).step_by(s.matches(from).count() / 12 + 1) {
                try_all(n, format!("{}{to}{}", &s[..at], &s[at + from.len()..]).as_bytes());
            }
        }
    }
}
#[test]
fn cancelling_every_importer() {
    for (n, b) in corpus() {
        let mut seen = vec![];
        taglio_io::import_bytes(&b, &options(n), &mut |x| {
            seen.push(x);
            true
        })
        .unwrap();
        assert!(seen.windows(2).all(|w| w[0] <= w[1] + 1e-9) && seen.iter().all(|x| (0. ..=1.).contains(x)), "{n}: {seen:?}");
        for stop in 0..seen.len().min(8) {
            let mut k = 0;
            let r = taglio_io::import_bytes(&b, &options(n), &mut |_| {
                k += 1;
                k <= stop
            });
            assert!(matches!(r, Err(IoError::Cancelled)), "{n} at step {stop}");
            assert_eq!(k, stop + 1, "{n} stops at once");
        }
    }
}
#[test]
fn hostile_nesting_and_expansion() {
    let deep = format!(
        "<svg xmlns=\"http://www.w3.org/2000/svg\" width=\"9\" height=\"9\">{}{}</svg>",
        "<g opacity=\".5\">".repeat(5000),
        "</g>".repeat(5000)
    );
    try_all("a.svg", deep.as_bytes());
    try_all("a.pdf", &export("pdf", &sample(false)).bytes.repeat(3));
    // Ten blocks that each insert the next one a hundred times.
    let mut s = String::from("0\nSECTION\n2\nBLOCKS\n");
    for k in 0..10 {
        s += &format!("0\nBLOCK\n2\nB{k}\n0\nINSERT\n8\n0\n2\nB{}\n70\n10\n71\n10\n44\n1\n45\n1\n0\nENDBLK\n", k + 1);
    }
    s += "0\nBLOCK\n2\nB10\n0\nLINE\n8\n0\n10\n0\n20\n0\n11\n1\n21\n1\n0\nENDBLK\n0\nENDSEC\n0\nSECTION\n2\nENTITIES\n0\nINSERT\n8\n0\n2\nB0\n10\n0\n20\n0\n0\nENDSEC\n0\nEOF\n";
    assert!(matches!(taglio_io::import_bytes(s.as_bytes(), &options("a.dxf"), &mut go), Err(IoError::TooLarge(_))));
}
proptest::proptest! {
    #![proptest_config(proptest::prelude::ProptestConfig::with_cases(64))]
    #[test]
    fn polygons_round_trip(pts in proptest::collection::vec((0.0..300.0f64, 0.0..200.0f64), 3..20), bulge in -2.0..2.0f64) {
        let mut p = Project::new(300., 200.);
        let mut c = Contour { closed: true, ..Default::default() };
        pts.iter().for_each(|q| c.push((*q).into(), Segment::Line));
        c.nodes[0].seg = Segment::Arc { bulge };
        p.shapes.push(Arc::new(Shape::path(PathData { contours: vec![c.clone()] }, Some(p.operations[0].id))));
        let b = PathData { contours: vec![c] }.bounds().unwrap();
        // Shapes beyond the page move with it; that has its own test.
        proptest::prop_assume!(b.x0 >= 0. && b.y0 >= 0.);
        for id in ["svg", "dxf", "pdf"] {
            let i = import(&format!("x.{id}"), &export(id, &p).bytes);
            let d = deviation(&merged(&expected(&p), |_| true), &merged(&leaves(&i.project), |_| true));
            proptest::prop_assert!(d < 1e-3, "{id}: {d}");
        }
    }
}
