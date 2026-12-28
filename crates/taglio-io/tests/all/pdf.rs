use crate::*;
use lopdf::{Document, Object, Stream, dictionary};
use taglio_io::IoError;

const PT: f64 = 25.4 / 72.;

/// Document made with an independent writer. `edit` adds to the page dictionary and resources.
fn make(content: &[u8], edit: impl Fn(&mut Document, &mut lopdf::Dictionary, &mut lopdf::Dictionary)) -> Vec<u8> {
    let mut d = Document::with_version("1.5");
    let pages = d.new_object_id();
    let c = d.add_object(Stream::new(dictionary! {}, content.to_vec()));
    let mut page = dictionary! { "Type" => "Page", "Parent" => pages, "Contents" => c };
    let mut res = dictionary! {};
    edit(&mut d, &mut page, &mut res);
    page.set("Resources", res);
    let page = d.add_object(page);
    let second = d.add_object(dictionary! { "Type" => "Page", "Parent" => pages });
    d.objects.insert(pages, dictionary! { "Type" => "Pages", "Kids" => vec![page.into(), second.into()], "Count" => 2, "MediaBox" => vec![0.into(), 0.into(), 200.into(), 100.into()] }.into());
    let cat = d.add_object(dictionary! { "Type" => "Catalog", "Pages" => pages });
    d.trailer.set("Root", cat);
    d.compress();
    let mut v = vec![];
    d.save_to(&mut v).unwrap();
    v
}
fn plain(content: &[u8]) -> Imported {
    import("x.pdf", &make(content, |_, _, _| {}))
}
#[test]
fn round_trip_in_both_flavours() {
    let p = sample(true);
    for id in ["pdf", "ai"] {
        let e = export(id, &p);
        let i = import(&format!("x.{id}"), &e.bytes);
        assert_eq!(i.report.format, id);
        assert_round_trip(&p, &i, true, 1e-3);
        near(i.project.workspace.0, 300., 1e-3);
        let s = i.project.shapes.iter().find(|s| s.is_raster()).unwrap();
        let ShapeKind::Bitmap(b) = &s.kind else { panic!() };
        near(b.width, 30., 1e-3);
        let o = p.shapes.last().unwrap();
        assert!((o.transform * Point::new(15., 10.)).distance(s.transform * Point::new(15., 10.)) < 1e-3);
        let (a, z) = (image::load_from_memory(&png(6, 4)).unwrap(), image::load_from_memory(&i.project.resources[&b.image].bytes).unwrap());
        assert_eq!(a.to_rgb8(), z.to_rgb8());
        assert_eq!(has(&e.report.warnings, "Illustrator"), id == "ai");
    }
}
#[test]
fn an_independent_reader_agrees() {
    let b = export("pdf", &sample(true)).bytes;
    let d = Document::load_mem_with_options(&b, lopdf::LoadOptions { strict: true, ..Default::default() }).unwrap();
    let pages = d.get_pages();
    assert_eq!(pages.len(), 1);
    let page = d.get_dictionary(pages[&1]).unwrap();
    let media: Vec<f64> = page.get(b"MediaBox").unwrap().as_array().unwrap().iter().map(|o| o.as_float_f64().unwrap()).collect();
    near(media[2] * PT, 300., 1e-4);
    let img = d.get_page_images(pages[&1]).unwrap();
    assert_eq!((img.len(), img[0].width, img[0].height), (1, 6, 4));
    let content = String::from_utf8(d.get_page_content(pages[&1])).unwrap();
    assert!(content.contains("f*") && content.contains("0.839216 0.188235 0.192157 RG"));
}
#[test]
fn operators_colors_and_state() {
    let i = plain(
        b"0.5 g 10 10 20 10 re f\nq 2 0 0 2 100 0 cm 1 0 0 RG 5 5 m 10 5 l 10 10 l s Q\n0 1 1 0 K 0 50 m 10 60 20 60 v 30 40 40 50 y S\n\
          0 0 1 rg 0 0 1 RG 150 50 10 10 re B\nBT /F1 12 Tf (a) Tj [(b) 3 (c)] TJ ET\n[3 2] 0 d 0 90 m 50 90 l S",
    );
    let v = leaves(&i.project);
    near_rect(v[0].2.bounds(), (10. * PT, 10. * PT, 30. * PT, 20. * PT), 1e-6);
    assert_eq!((v[0].0, v[0].1), (ProcessMode::Fill, [128; 3]));
    near_rect(v[1].2.bounds(), (110. * PT, 10. * PT, 120. * PT, 20. * PT), 1e-6);
    assert!(v[1].2.contours[0].closed && v[1].1 == [255, 0, 0] && v[1].0 == ProcessMode::Line);
    assert_eq!((v[2].1, v[2].2.contours[0].nodes.len()), ([255, 0, 0], 3));
    assert_eq!(i.project.operation(i.project.shapes[3].operation.unwrap()).unwrap().layers.len(), 2);
    for w in ["text was left out; convert it to outlines in the original application (2 times)", "dashed", "page 1 of 2"] {
        assert!(has(&i.report.warnings, w), "{w}: {:?}", i.report.warnings);
    }
}
#[test]
fn page_boxes_rotation_and_user_unit() {
    let content = b"60 30 10 5 re f";
    let b = |rot: i64| {
        make(content, move |_, p, _| {
            p.set("CropBox", vec![50.into(), 20.into(), 150.into(), 80.into()]);
            p.set("Rotate", rot);
            p.set("UserUnit", 2);
        })
    };
    let k = 2. * PT;
    // The crop is 100 x 60; the rectangle lies at (10, 10) to (20, 15) in it.
    for (rot, size, r) in [
        (0, (100., 60.), (10., 10., 20., 15.)),
        (90, (60., 100.), (10., 80., 15., 90.)),
        (180, (100., 60.), (80., 45., 90., 50.)),
        (-90, (60., 100.), (45., 10., 50., 20.)),
    ] {
        let i = import("x.pdf", &b(rot));
        near(i.project.workspace.0, size.0 * k, 1e-6);
        near(i.project.workspace.1, size.1 * k, 1e-6);
        near_rect(leaves(&i.project)[0].2.bounds(), (r.0 * k, r.1 * k, r.2 * k, r.3 * k), 1e-6);
    }
    let o = ImportOptions { page: 2, ..options("x.pdf") };
    assert!(has(&taglio_io::import_bytes(&b(0), &o, &mut go).unwrap().report.warnings, "nothing that can be used"));
    let o = ImportOptions { page: 3, ..options("x.pdf") };
    assert!(taglio_io::import_bytes(&b(0), &o, &mut go).unwrap_err().to_string().contains("page 3 does not exist"));
}
#[test]
fn forms_images_layers_and_spot_colors() {
    let b = make(b"q 0.5 0 0 0.5 20 0 cm /Fm Do Q q 40 0 0 20 100 50 cm /Im Do Q 1 0 0 rg q 10 0 0 10 0 80 cm /Mask Do Q /Spot cs 1 scn 0 0 5 5 re f\n/OC /Hid BDC 9 9 9 9 re f EMC /Loop Do /J Do q 0 0 10 10 re W n 5 5 50 50 re f 100 5 5 5 re f Q\nq 8 0 0 8 180 0 cm BI /W 2 /H 2 /BPC 8 /CS /G ID \x00\xff\xff\x00 EI Q", |d, page, r| {
        let fm = d.add_object(Stream::new(dictionary! { "Type" => "XObject", "Subtype" => "Form", "BBox" => vec![0.into(), 0.into(), 100.into(), 100.into()], "Matrix" => vec![1.into(), 0.into(), 0.into(), 1.into(), 10.into(), 0.into()] }, b"0 0 20 20 re S 30 0 20 20 re S".to_vec()));
        let looped = d.new_object_id();
        d.objects.insert(looped, Stream::new(dictionary! { "Subtype" => "Form", "Resources" => dictionary! { "XObject" => dictionary! { "Loop" => looped } } }, b"/Loop Do".to_vec()).into());
        let soft = d.add_object(Stream::new(dictionary! { "Subtype" => "Image", "Width" => 1, "Height" => 1, "ColorSpace" => "DeviceGray", "BitsPerComponent" => 8 }, vec![100]));
        let table = Object::String(vec![255, 0, 0, 0, 0, 255], lopdf::StringFormat::Hexadecimal);
        let im = d.add_object(Stream::new(dictionary! { "Subtype" => "Image", "Width" => 3, "Height" => 2, "ColorSpace" => vec!["Indexed".into(), "DeviceRGB".into(), 1.into(), table], "BitsPerComponent" => 1, "SMask" => soft }, vec![0b0100_0000, 0b1010_0000]));
        let mask = d.add_object(Stream::new(dictionary! { "Subtype" => "Image", "Width" => 8, "Height" => 1, "ImageMask" => true }, vec![0b0000_1111]));
        let jpg = encode(&image::DynamicImage::ImageLuma8(image::GrayImage::from_pixel(8, 8, image::Luma([77]))), image::ImageFormat::Jpeg);
        let j = d.add_object(Stream::new(dictionary! { "Subtype" => "Image", "Width" => 8, "Height" => 8, "ColorSpace" => "DeviceGray", "BitsPerComponent" => 8, "Filter" => "DCTDecode" }, jpg));
        r.set("XObject", dictionary! { "Fm" => fm, "Im" => im, "Mask" => mask, "Loop" => looped, "J" => j });
        let tint = dictionary! { "FunctionType" => 2, "Domain" => vec![0.into(), 1.into()], "C0" => vec![0.into(); 4], "C1" => vec![0.into(), 1.into(), 0.into(), 0.into()], "N" => 1 };
        r.set("ColorSpace", dictionary! { "Spot" => vec!["Separation".into(), "Pink".into(), "DeviceCMYK".into(), tint.into()] });
        let layer = d.add_object(dictionary! { "Type" => "OCG" });
        r.set("Properties", dictionary! { "Hid" => layer });
        page.set("Test", layer);
    });
    // The layer is switched off in the catalogue.
    let mut d = Document::load_mem(&b).unwrap();
    let layer = d.get_dictionary(d.get_pages()[&1]).unwrap().get(b"Test").unwrap().clone();
    d.catalog_mut()
        .unwrap()
        .set("OCProperties", dictionary! { "OCGs" => vec![layer.clone()], "D" => dictionary! { "OFF" => vec![layer] } });
    let mut b = vec![];
    d.save_to(&mut b).unwrap();
    let i = import("x.pdf", &b);
    let v = leaves(&i.project);
    let ShapeKind::Group { children } = &i.project.shapes[0].kind else { panic!("forms become groups") };
    assert_eq!(children.len(), 2);
    near_rect(v[0].2.bounds(), (25. * PT, 0., 35. * PT, 10. * PT), 1e-6);
    let spot = v.iter().find(|x| x.2.bounds().unwrap().width() < 6. * PT && x.0 == ProcessMode::Fill).unwrap();
    assert_eq!(spot.1, [255, 0, 255]);
    let img: Vec<_> = i
        .project
        .shapes
        .iter()
        .filter_map(|s| if let ShapeKind::Bitmap(b) = &s.kind { Some(i.project.resources[&b.image].bytes.clone()) } else { None })
        .collect();
    assert_eq!(img.len(), 4);
    let a = image::load_from_memory(&img[0]).unwrap().to_rgba8();
    assert_eq!(
        (a.dimensions(), a.get_pixel(0, 0).0, a.get_pixel(1, 0).0, a.get_pixel(0, 1).0),
        ((3, 2), [255, 0, 0, 100], [0, 0, 255, 100], [0, 0, 255, 100])
    );
    let m = image::load_from_memory(&img[1]).unwrap().to_rgba8();
    assert_eq!((m.get_pixel(0, 0).0, m.get_pixel(7, 0)[3]), ([255, 0, 0, 255], 0));
    assert!(img[2].starts_with(&[0xFF, 0xD8]), "JPEG data is kept");
    let s = image::load_from_memory(&img[3]).unwrap().to_luma8();
    assert_eq!(s.as_raw(), &[0, 255, 255, 0]);
    for w in ["hidden layers", "contains itself", "clipping was ignored", "completely outside"] {
        assert!(has(&i.report.warnings, w), "{w}: {:?}", i.report.warnings);
    }
}
#[test]
fn encrypted_and_postscript_files_are_explained() {
    let b = make(b"0 0 5 5 re f", |_, _, _| {});
    let mut d = Document::load_mem(&b).unwrap();
    d.trailer.set("ID", vec![Object::string_literal("1234567890123456"), Object::string_literal("1234567890123456")]);
    let v = lopdf::EncryptionVersion::V2 {
        document: &d,
        owner_password: "o",
        user_password: "u",
        key_length: 128,
        permissions: lopdf::Permissions::all(),
    };
    let s = lopdf::EncryptionState::try_from(v).unwrap();
    d.encrypt(&s).unwrap();
    let mut b = vec![];
    d.save_to(&mut b).unwrap();
    let e = taglio_io::import_bytes(&b, &options("x.pdf"), &mut go).unwrap_err();
    assert!(matches!(e, IoError::Encrypted), "{e:?}");
    let e = taglio_io::import_bytes(b"%!PS-Adobe-3.0\n%%Creator: Adobe Illustrator(R) 8.0\n", &options("old.ai"), &mut go).unwrap_err();
    assert!(e.to_string().contains("Create PDF Compatible File"), "{e}");
    let info = make(b"BT (This file was saved without PDF Content.) Tj ET", |_, p, _| {
        p.set("PieceInfo", dictionary! { "Illustrator" => dictionary! {} })
    });
    let e = taglio_io::import_bytes(&info, &options("new.ai"), &mut go).unwrap_err();
    assert!(e.to_string().contains("Create PDF Compatible File"), "{e}");
}
#[test]
fn transparency_crop_and_mask_survive_export() {
    let mut p = sample(true);
    let s = Arc::make_mut(p.shapes.last_mut().unwrap());
    let ShapeKind::Bitmap(b) = &mut s.kind else { panic!() };
    // Left two thirds, minus the lower half by the mask. Pixels are 5 x 5 mm.
    b.crop = Some(Rect::new(-15., -10., 5., 10.));
    b.mask = Some(PathData::rect(Rect::new(-15., 0., 15., 10.), 0.));
    for id in ["pdf", "svg"] {
        let i = import(&format!("x.{id}"), &export(id, &p).bytes);
        let s = i.project.shapes.iter().find(|s| s.is_raster()).unwrap();
        let ShapeKind::Bitmap(b) = &s.kind else { panic!() };
        near(b.width, 20., 1e-3);
        assert!((p.shapes.last().unwrap().transform * Point::new(-5., 0.)).distance(s.transform * Point::ZERO) < 1e-3);
        let a = image::load_from_memory(&i.project.resources[&b.image].bytes).unwrap().to_rgba8();
        assert_eq!((a.dimensions(), a.get_pixel(3, 1).0, a.get_pixel(3, 2)[3]), ((4, 4), [120, 60, 200, 255], 0));
    }
}
