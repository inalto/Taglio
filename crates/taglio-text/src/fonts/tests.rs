use super::*;
use proptest::prelude::*;
use std::f64::consts::PI;
use taglio_geometry::Rect;

/// Hand-made TrueType font "Boxy": A, H, V, X, O, Q and space, 1000 units per em, capitals 700 high.
/// `kern` and `gpos` add a pair adjustment of -100 for A V.
mod boxy {
    fn b16(v: &mut Vec<u8>, x: i32) {
        v.extend((x as i16).to_be_bytes());
    }
    fn glyf(contours: &[&[(i32, i32)]]) -> Vec<u8> {
        let mut g = vec![];
        if contours.is_empty() {
            return g;
        }
        let all: Vec<(i32, i32)> = contours.iter().flat_map(|c| c.iter().copied()).collect();
        b16(&mut g, contours.len() as i32);
        for f in
            [all.iter().map(|p| p.0).min(), all.iter().map(|p| p.1).min(), all.iter().map(|p| p.0).max(), all.iter().map(|p| p.1).max()]
        {
            b16(&mut g, f.unwrap());
        }
        let mut n = -1;
        for c in contours {
            n += c.len() as i32;
            b16(&mut g, n);
        }
        b16(&mut g, 0);
        g.extend(std::iter::repeat_n(1u8, all.len()));
        for axis in [0, 1] {
            let mut last = 0;
            for p in &all {
                let v = if axis == 0 { p.0 } else { p.1 };
                b16(&mut g, v - last);
                last = v;
            }
        }
        while g.len() % 4 != 0 {
            g.push(0);
        }
        g
    }
    fn gpos() -> Vec<u8> {
        let mut v = vec![];
        for x in [1, 0, 10, 30, 44] {
            b16(&mut v, x);
        }
        // Script list: DFLT with one default language using feature 0.
        b16(&mut v, 1);
        v.extend(b"DFLT");
        b16(&mut v, 8);
        for x in [4, 0, 0, -1, 1, 0] {
            b16(&mut v, x);
        }
        // Feature list: kern with lookup 0.
        b16(&mut v, 1);
        v.extend(b"kern");
        b16(&mut v, 8);
        for x in [0, 1, 0] {
            b16(&mut v, x);
        }
        // Lookup list: one pair lookup, format 1.
        for x in [1, 4, 2, 0, 1, 8] {
            b16(&mut v, x);
        }
        for x in [1, 12, 4, 0, 1, 18] {
            b16(&mut v, x);
        }
        for x in [1, 1, 1] {
            b16(&mut v, x);
        }
        for x in [1, 3, -100] {
            b16(&mut v, x);
        }
        v
    }
    pub fn font(family: &str, kern: bool, with_gpos: bool) -> Vec<u8> {
        let bar = |x0, y0, x1, y1| vec![(x0, y0), (x0, y1), (x1, y1), (x1, y0)];
        let ring: Vec<(i32, i32)> = vec![(100, 100), (500, 100), (500, 600), (100, 600)];
        let shapes: Vec<Vec<Vec<(i32, i32)>>> = vec![
            vec![bar(0, 0, 500, 700)],                                 // .notdef
            vec![bar(0, 0, 600, 700)],                                 // A: fills its advance
            vec![bar(50, 0, 550, 700)],                                // H
            vec![bar(0, 0, 600, 700)],                                 // V
            vec![bar(0, 300, 600, 400), bar(250, 0, 350, 700)],        // X: overlapping bars
            vec![bar(0, 0, 600, 700), ring.clone()],                   // O
            vec![bar(0, 0, 600, 700), ring, bar(300, -100, 400, 300)], // Q: tail across the hole
            vec![],                                                    // space
        ];
        let glyphs: Vec<Vec<u8>> = shapes.iter().map(|s| glyf(&s.iter().map(|c| &c[..]).collect::<Vec<_>>())).collect();
        let (mut glyf, mut loca) = (vec![], vec![]);
        for g in &glyphs {
            loca.extend((glyf.len() as u32).to_be_bytes());
            glyf.extend(g);
        }
        loca.extend((glyf.len() as u32).to_be_bytes());
        let n = glyphs.len() as i32;
        let mut head = vec![0, 1, 0, 0, 0, 1, 0, 0, 0, 0, 0, 0, 0x5F, 0x0F, 0x3C, 0xF5, 0, 0];
        b16(&mut head, 1000);
        head.extend([0; 16]);
        for x in [0, -100, 600, 700, 0, 8, 2, 1, 0] {
            b16(&mut head, x);
        }
        let mut hhea = vec![0, 1, 0, 0];
        for x in [800, -200, 0, 600, 0, 0, 600, 1, 0, 0, 0, 0, 0, 0, 0, 1] {
            b16(&mut hhea, x);
        }
        let mut hmtx = vec![];
        b16(&mut hmtx, 600);
        (0..n).for_each(|_| b16(&mut hmtx, 0));
        let mut maxp = vec![0, 1, 0, 0];
        b16(&mut maxp, n);
        maxp.extend([0; 26]);
        // One format 0 subtable, declared as Unicode.
        let mut cmap = vec![0, 0, 0, 1, 0, 0, 0, 3, 0, 0, 0, 12, 0, 0, 1, 6, 0, 0];
        let map = |c: u8| b" AHVXOQ".iter().position(|k| *k == c).map_or(0, |i| if i == 0 { 7 } else { i as u8 });
        cmap.extend((0..=255u8).map(map));
        let utf16: Vec<u8> = family.encode_utf16().flat_map(u16::to_be_bytes).collect();
        let mut name = vec![];
        for x in [0, 2, 30, 3, 1, 0x409, 1, utf16.len() as i32, 0, 3, 1, 0x409, 6, utf16.len() as i32, 0] {
            b16(&mut name, x);
        }
        name.extend(utf16);
        let mut tables: Vec<(&[u8; 4], Vec<u8>)> =
            vec![(b"cmap", cmap), (b"glyf", glyf), (b"head", head), (b"hhea", hhea), (b"hmtx", hmtx)];
        if kern {
            let mut k = vec![];
            for x in [0, 1, 0, 20, 1, 1, 6, 0, 0, 1, 3, -100] {
                b16(&mut k, x);
            }
            tables.push((b"kern", k));
        }
        tables.extend([(b"loca", loca), (b"maxp", maxp), (b"name", name)]);
        if with_gpos {
            tables.insert(0, (b"GPOS", gpos()));
        }
        let mut f = vec![0, 1, 0, 0];
        for x in [tables.len() as i32, 0, 0, 0] {
            b16(&mut f, x);
        }
        let mut at = 12 + 16 * tables.len();
        for (tag, t) in &tables {
            f.extend(*tag);
            f.extend([0; 4]);
            f.extend((at as u32).to_be_bytes());
            f.extend((t.len() as u32).to_be_bytes());
            at += t.len().next_multiple_of(4);
        }
        for (_, t) in &tables {
            f.extend(t);
            f.resize(f.len().next_multiple_of(4), 0);
        }
        f
    }
}

fn stroke(text: &str) -> TextShape {
    TextShape { text: text.into(), font: stroke::FAMILY.into(), ..Default::default() }
}
fn boxy(text: &str) -> TextShape {
    TextShape { text: text.into(), font: "Boxy".into(), height: 7.0, ..Default::default() }
}
fn engine(kern: bool, gpos: bool) -> TextEngine {
    let mut e = TextEngine::empty();
    assert_eq!(e.add_font_bytes(boxy::font("Boxy", kern, gpos)).unwrap(), ["Boxy"]);
    e
}
fn draw(e: &TextEngine, t: &TextShape) -> PathData {
    e.text(t, &VariableContext::default()).unwrap()
}
fn bounds(t: &TextShape) -> Rect {
    draw(&engine(false, false), t).bounds().unwrap()
}
fn close(a: f64, b: f64) -> bool {
    (a - b).abs() < 1e-6
}
/// Area covered with the even-odd rule, by sampling the exact polygons.
fn area(p: &PathData) -> f64 {
    boolean::regions(&p.flatten(0.001)).iter().flatten().map(|c| taglio_geometry::Polyline::new(c.clone(), true).signed_area()).sum()
}

#[test]
fn engine_is_send_and_sync() {
    fn check<T: OutlineProvider>() {}
    check::<TextEngine>();
}
#[test]
fn capital_height_is_exact() {
    for h in [1.0, 10.0, 33.3] {
        let b = draw(&TextEngine::empty(), &TextShape { height: h, ..stroke("H") }).bounds().unwrap();
        assert!(close(b.y0, 0.0) && close(b.y1, h));
        let b = bounds(&TextShape { height: h, ..boxy("H") });
        assert!(close(b.y0, 0.0) && close(b.y1, h));
    }
}
#[test]
fn built_in_font_draws_open_paths_only() {
    let all: String = (32u8..=126).map(char::from).collect::<String>().replace('{', "{{").replace('}', "}}");
    let p = draw(&TextEngine::empty(), &stroke(&all));
    assert!(p.contours.iter().all(|c| !c.closed));
    assert!(TextEngine::empty().diagnose(&stroke(&all)).is_empty());
}
#[test]
fn alignment() {
    let w = 12.0;
    for (h, x0) in [(HAlign::Left, 0.0), (HAlign::Center, -w / 2.0), (HAlign::Right, -w)] {
        let b = bounds(&TextShape { h_align: h, ..boxy("AA") });
        assert!(close(b.x0, x0) && close(b.x1, x0 + w), "{b:?}");
    }
    // Pitch 10, descender -2, capitals 7.
    for (v, y1) in [(VAlign::Baseline, 7.0), (VAlign::Top, 0.0), (VAlign::Middle, 8.5), (VAlign::Bottom, 19.0)] {
        let b = bounds(&TextShape { v_align: v, ..boxy("A\r\nA") });
        assert!(close(b.y1, y1) && close(b.height(), 17.0), "{v:?} {b:?}");
    }
    // Lines of different length are centred on each other.
    let p = draw(&engine(false, false), &TextShape { h_align: HAlign::Center, ..boxy("AAA\nA") });
    assert!(close(p.contours[3].bounds().unwrap().center().x, 0.0));
}
#[test]
fn spacing_and_case() {
    assert!(close(bounds(&TextShape { letter_spacing: 50.0, ..boxy("AAA") }).x1, 18.0 + 7.0));
    assert!(close(bounds(&TextShape { line_spacing: 100.0, ..boxy("A\nA") }).y0, -17.0));
    assert!(close(bounds(&boxy("A\tA")).x1, 36.0));
    let e = engine(false, false);
    assert_eq!(draw(&e, &TextShape { upper_case: true, ..boxy("ahv") }), draw(&e, &boxy("AHV")));
}
#[test]
fn kerning_from_both_tables() {
    for (k, g) in [(true, false), (false, true), (true, true)] {
        let e = engine(k, g);
        assert!(close(draw(&e, &boxy("AV")).bounds().unwrap().x1, 11.0), "{k} {g}");
        assert!(close(draw(&e, &boxy("VA")).bounds().unwrap().x1, 12.0));
    }
}
#[test]
fn squeeze_only_shrinks() {
    for (fit, w) in [(6.0, 6.0), (100.0, 12.0)] {
        let b = bounds(&TextShape { fit_width: Some(fit), h_align: HAlign::Center, ..boxy("AA") });
        assert!(close(b.width(), w) && close(b.height(), 7.0) && close(b.center().x, 0.0));
    }
}
#[test]
fn weld_joins_touching_letters() {
    let e = engine(true, false);
    let p = draw(&e, &TextShape { weld: true, ..boxy("AV") });
    assert_eq!(p.contours.len(), 1);
    assert!((area(&p) - 77.0).abs() < 1e-3);
    // Single-line fonts have nothing to weld; this is reported.
    let t = TextShape { weld: true, ..stroke("AB") };
    assert_eq!(draw(&e, &t), draw(&e, &stroke("AB")));
    assert!(e.diagnose(&t)[0].contains("Weld"));
}
#[test]
fn overlapping_contours_fill_like_the_font_says() {
    let e = engine(false, false);
    for (c, want) in [("O", 42.0 - 20.0), ("X", 6.0 + 7.0 - 1.0), ("Q", 22.0 + 1.0 + 2.0)] {
        let p = draw(&e, &boxy(c));
        assert!((area(&p) - want).abs() < 1e-3, "{c} {}", area(&p));
    }
    // Clean glyphs keep their original nodes.
    assert_eq!(draw(&e, &boxy("O")).contours.iter().map(|c| c.nodes.len()).collect::<Vec<_>>(), [4, 4]);
}
#[test]
fn text_on_a_line_equals_plain_text() {
    let e = engine(false, false);
    let guide = PathData::line(Point::ZERO, Point::new(50.0, 0.0));
    let (a, b) = (draw(&e, &boxy("AHV")), draw(&e, &TextShape { on_path: Some(guide.clone()), ..boxy("AHV") }));
    for (p, q) in a.contours.iter().zip(&b.contours) {
        assert!(p.nodes.iter().zip(&q.nodes).all(|(p, q)| p.p.distance(q.p) < 1e-9));
    }
    let r = draw(&e, &TextShape { on_path: Some(guide), h_align: HAlign::Right, ..boxy("AHV") }).bounds().unwrap();
    assert!(close(r.x1, 50.0));
}
#[test]
fn text_on_a_circle_stands_on_it() {
    let e = engine(false, false);
    let circle = PathData::ellipse(Point::ZERO, 40.0, 40.0);
    let t = TextShape { on_path: Some(circle), ..boxy("AAAA") };
    let p = draw(&e, &t);
    for c in &p.contours {
        // Rigid letters: same size, bottom edge tangent to the circle at its middle.
        assert!((c.signed_area().abs() - 42.0).abs() < 1e-6);
        let mid = c.nodes[0].p.midpoint(c.nodes[3].p);
        assert!((mid.to_vec2().hypot() - 40.0).abs() < 0.01, "{mid:?}");
    }
    assert!(!draw(&e, &TextShape { h_align: HAlign::Right, ..t.clone() }).is_empty());
    assert!(e.diagnose(&TextShape { text: "A".repeat(60), ..t }).iter().any(|m| m.contains("longer")));
}
#[test]
fn text_runs_straight_past_the_end_of_the_path() {
    let e = engine(false, false);
    let t = TextShape { on_path: Some(PathData::line(Point::ZERO, Point::new(0.0, 5.0))), ..boxy("AA") };
    assert!(close(draw(&e, &t).bounds().unwrap().y1, 12.0));
    assert_eq!(e.layout(&TextShape { on_path: Some(PathData::default()), ..t }, "A"), Err(TextError::EmptyPath));
}
#[test]
fn bending() {
    let e = engine(false, false);
    let at = |r: f64| {
        let p = draw(&e, &TextShape { bend_radius: r, ..boxy("AAA") });
        p.contours.iter().map(|c| c.nodes[0].p.midpoint(c.nodes[3].p)).collect::<Vec<_>>()
    };
    let (up, down) = (at(30.0), at(-30.0));
    // The middle letter stays; the outer ones sink or rise, on a circle through it.
    assert!(up[1].distance(Point::new(9.0, 0.0)) < 1e-9 && down[1].distance(Point::new(9.0, 0.0)) < 1e-9);
    assert!(up[0].y < -0.1 && up[2].y < -0.1 && down[0].y > 0.1);
    assert!((up[0].distance(Point::new(9.0, -30.0)) - 30.0).abs() < 1e-9);
    assert!((down[2].distance(Point::new(9.0, 30.0)) - 30.0).abs() < 1e-9);
    assert!(
        matches!(e.layout(&TextShape { bend_radius: 1.0, ..boxy("") }, "AAA"), Err(TextError::BendRadius(r)) if (r - 9.0 / PI).abs() < 1e-9)
    );
    assert!(e.layout(&TextShape { bend_radius: 15.0, ..boxy("") }, "A\nA\nA").is_err());
}
#[test]
fn missing_fonts_fall_back_and_are_reported() {
    let e = TextEngine::empty();
    for font in ["", "No Such Font 123"] {
        let t = TextShape { font: font.into(), ..stroke("Abc") };
        assert_eq!(draw(&e, &t), draw(&e, &stroke("Abc")));
        let m = e.diagnose(&t);
        assert!(m.len() == 1 && m[0].contains(stroke::FAMILY) && m[0].contains(font), "{m:?}");
    }
    assert!(e.diagnose(&TextShape { bold: true, ..stroke("a") })[0].contains("bold"));
}
#[test]
fn missing_characters_are_boxes_and_reported() {
    let e = engine(false, false);
    let m = e.diagnose(&boxy("AéZ"));
    assert!(m.len() == 1 && m[0].contains("U+00E9") && m[0].contains("'Z'"), "{m:?}");
    assert_eq!(draw(&e, &boxy("AéZ")).contours.len(), 3);
    assert!(e.diagnose(&stroke("שלום")).iter().any(|m| m.contains("right-to-left")));
    // Digits produced by variables are checked too.
    assert!(e.diagnose(&boxy("A{serial}"))[0].contains("'7'"));
    assert!(e.diagnose(&boxy("A{oops}"))[0].contains("oops"));
    assert!(e.diagnose_resolved(&boxy("A{csv:x}"), &VariableContext::default())[0].contains("CSV"));
    // Invisible characters are neither drawn nor missing.
    assert!(e.diagnose(&boxy("A\u{200b}\u{feff} A")).is_empty());
}
#[test]
fn italic_is_slanted_when_there_is_no_italic_face() {
    let e = engine(false, false);
    let b = draw(&e, &TextShape { italic: true, ..boxy("A") }).bounds().unwrap();
    assert!(close(b.x1, 6.0 + 7.0 * SLANT_DEG.to_radians().tan()));
    assert!(e.diagnose(&TextShape { bold: true, ..boxy("A") })[0].contains("bold"));
}
#[test]
fn shx_fonts() {
    let mut e = TextEngine::empty();
    // H as two strokes without a bar, 4 wide and 6 high, advance 6; a degree sign at 127.
    let h: &[u8] = &[0x64, 2, 0x40, 1, 0x6C, 2, 0x20, 0];
    e.add_shx("Demo.SHX", &crate::shx::tests::build(6, 2, &[(72, h), (127, &[0x10, 0]), (66, &[6, 0])])).unwrap();
    assert_eq!(e.families(), [stroke::FAMILY, "Demo.SHX"]);
    for name in ["demo.shx", "Demo"] {
        let t = TextShape { font: name.into(), ..boxy("HH°") };
        let p = draw(&e, &t);
        assert_eq!(p.contours.len(), 5);
        let b = p.contours[2].bounds().unwrap();
        assert!(close(b.x0, 7.0) && close(b.y1, 7.0), "{b:?}");
        assert!(e.diagnose(&t).is_empty());
    }
    let broken = TextShape { font: "demo.shx".into(), ..boxy("B") };
    assert!(e.text(&broken, &VariableContext::default()).unwrap_err().contains("shape 66"));
    assert!(!e.diagnose(&broken).is_empty());
    assert!(matches!(e.add_shx("x.shx", b"nope"), Err(TextError::Shx(ShxError::NotShx))));
}
#[test]
fn bad_input_is_an_error() {
    let mut e = TextEngine::empty();
    assert_eq!(e.add_font_bytes(vec![1, 2, 3]), Err(TextError::NotAFont));
    for h in [0.0, -1.0, f64::NAN, f64::INFINITY] {
        assert_eq!(e.layout(&TextShape { height: h, ..stroke("") }, "A"), Err(TextError::Height));
    }
    assert!(e.layout(&TextShape { fit_width: Some(0.0), ..stroke("") }, "A").is_err());
    assert!(e.layout(&TextShape { letter_spacing: f64::NAN, ..stroke("") }, "A").is_err());
    assert_eq!(e.layout(&stroke(""), ""), Ok(PathData::default()));
    assert_eq!(e.layout(&TextShape { bend_radius: 5.0, weld: true, ..stroke("") }, " \n "), Ok(PathData::default()));
}
#[test]
fn damaged_fonts_never_panic() {
    let good = boxy::font("Boxy", true, true);
    for i in (0..good.len()).step_by(3) {
        let mut f = good.clone();
        f[i] ^= 0xFF;
        let mut e = TextEngine::empty();
        if e.add_font_bytes(f).is_ok() {
            let _ = e.text(&boxy("AVXQ H"), &VariableContext::default());
        }
    }
}
#[test]
fn added_fonts_win_and_variables_apply() {
    let mut e = engine(false, false);
    e.add_font_bytes(boxy::font("Boxy", true, false)).unwrap();
    assert!(close(draw(&e, &boxy("AV")).bounds().unwrap().x1, 11.0));
    let mut ctx = VariableContext::default();
    ctx.sources.current = 41;
    let t = TextShape { variable_offset: 1, ..stroke("N{serial:04}") };
    assert_eq!(e.text(&t, &ctx).unwrap(), draw(&e, &stroke("N0042")));
}
#[test]
fn system_fonts_work_or_fall_back() {
    let e = TextEngine::system();
    let t = TextShape { font: "No Such Font 123".into(), ..stroke("Hamburg 0") };
    assert!(e.diagnose(&t)[0].contains("not installed"));
    let p = draw(&e, &t);
    if e.families().len() == 1 {
        assert_eq!(p, draw(&e, &stroke("Hamburg 0")));
        return;
    }
    // Deterministic, whatever is installed.
    assert_eq!(p, draw(&TextEngine::system(), &t));
    let h = draw(&e, &TextShape { text: "H".into(), ..t.clone() }).bounds().unwrap();
    assert!((h.height() - 10.0).abs() < 0.01, "{h:?}");
    for bold in [false, true] {
        for font in ["Arial", "Bahnschrift", "DejaVu Sans"] {
            let w = draw(&e, &TextShape { font: font.into(), bold, weld: true, ..t.clone() });
            assert!(w.contours.iter().all(|c| c.closed) || e.families().len() == 1);
        }
    }
}
proptest! {
    #![proptest_config(ProptestConfig::with_cases(64))]
    #[test]
    fn layout_is_total_and_finite(s in "\\PC{0,20}", r in -50.0f64..50.0, fit in 0.1f64..100.0, sp in -80.0f64..80.0, v in 0u8..4) {
        let e = engine(true, true);
        let v_align = [VAlign::Baseline, VAlign::Bottom, VAlign::Middle, VAlign::Top][usize::from(v)];
        for font in ["Boxy", stroke::FAMILY] {
            let t = TextShape { font: font.into(), bend_radius: r, fit_width: Some(fit), letter_spacing: sp, v_align, ..Default::default() };
            if let Ok(p) = e.layout(&t, &s) {
                prop_assert!(p.contours.iter().flat_map(|c| &c.nodes).all(|n| n.p.is_finite()));
            }
            let flat = e.layout(&TextShape { bend_radius: 0.0, ..t }, &s).unwrap();
            prop_assert!(flat.bounds().is_none_or(|b| b.width() <= fit + 1e-6));
        }
    }
}

/// Signature of an outline that ignores where it stands.
fn shape_of(e: &TextEngine, font: &str, text: &str) -> (usize, usize, f64) {
    let t = TextShape { font: font.into(), ..stroke("") };
    let p = e.layout(&t, text).unwrap();
    (p.contours.len(), p.contours.iter().map(|c| c.nodes.len()).sum(), p.bounds().map_or(0.0, |b| b.width()))
}
/// First installed family that has outlines for all of `text`.
fn family_with(e: &TextEngine, names: &[&str], text: &str) -> Option<String> {
    names.iter().map(|n| n.to_string()).chain(e.families()).find(|f| {
        f != stroke::FAMILY
            && e.families().contains(f)
            && e.diagnose(&TextShape { font: f.clone(), ..stroke(text) }).is_empty()
            && !e.layout(&TextShape { font: f.clone(), ..stroke("") }, text).unwrap().contours.is_empty()
    })
}
#[test]
fn arabic_letters_join_and_run_from_the_right() {
    let e = TextEngine::system();
    let word = "سلام";
    let Some(f) = family_with(&e, &["Arial", "Segoe UI", "Tahoma", "Geeza Pro", "Noto Sans Arabic", "DejaVu Sans"], word) else {
        eprintln!("skipped: no Arabic font on this computer");
        return;
    };
    // Joined forms are narrower than isolated letters, which a joiner blocker between them forces.
    let apart = shape_of(&e, &f, "س\u{200c}ل\u{200c}ا\u{200c}م");
    assert!(shape_of(&e, &f, word).2 < apart.2 * 0.95, "{f}");
    // The first letter stands on the right: writing only it and a space in front keeps the picture at the right end.
    let t = |s: &str| e.layout(&TextShape { font: f.clone(), ..stroke("") }, s).unwrap().bounds().unwrap();
    assert!(t("م ا").x1 > t("م").width() * 1.5);
    // Letter spacing must not tear the word apart.
    let spaced = e.layout(&TextShape { font: f.clone(), letter_spacing: 100.0, ..stroke("") }, word).unwrap().bounds().unwrap();
    assert!((spaced.width() - t(word).width()).abs() < 1e-6);
}
#[test]
fn mixed_directions_are_ordered_like_unicode_says() {
    let e = TextEngine::system();
    let Some(f) = family_with(&e, &["Arial", "Segoe UI", "Tahoma", "Arial Hebrew", "DejaVu Sans"], "שלוםAB") else {
        eprintln!("skipped: no Hebrew font on this computer");
        return;
    };
    let t = |s: &str| e.layout(&TextShape { font: f.clone(), ..stroke("") }, s).unwrap();
    // The letters are stored in reading order but drawn from the right; overriding the direction gives the mirror order.
    let (a, b) = (t("אב"), t("\u{202d}בא\u{202c}"));
    assert_eq!(a.contours.len(), b.contours.len());
    let (p, q) = (a.bounds().unwrap(), b.bounds().unwrap());
    assert!((p.width() - q.width()).abs() < 1e-6 && (p.x0 - q.x0).abs() < 1e-6);
    // Latin letters inside keep their own direction.
    let mixed = t("אAB");
    let latin = t("AB");
    let first = |p: &PathData| p.contours[0].nodes.len();
    assert_eq!(first(&mixed), first(&latin));
}
#[test]
fn indic_vowels_are_reordered() {
    let e = TextEngine::system();
    let Some(f) = family_with(&e, &["Nirmala UI", "Mangal", "Kohinoor Devanagari", "Noto Sans Devanagari", "Lohit Devanagari"], "कि")
    else {
        eprintln!("skipped: no Devanagari font on this computer");
        return;
    };
    let t = |s: &str| e.layout(&TextShape { font: f.clone(), ..stroke("") }, s).unwrap();
    // The sign for i is written before the consonant although it follows in the text.
    let (ka, ki) = (t("क").bounds().unwrap(), t("कि").bounds().unwrap());
    assert!(ki.width() > ka.width());
    // A conjunct is one shape, not two letters with a visible stroke below.
    assert!(t("क्ष").bounds().unwrap().width() < t("कष").bounds().unwrap().width());
}
#[test]
fn right_to_left_needs_a_real_font() {
    assert!(engine(false, false).diagnose(&stroke("שלום")).iter().any(|m| m.contains("TrueType")));
}
