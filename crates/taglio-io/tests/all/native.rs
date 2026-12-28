use crate::*;
use taglio_io::IoError;
use taglio_io::native::*;

fn repack(bytes: &[u8], edit: impl Fn(&str, Vec<u8>) -> Option<Vec<u8>>) -> Vec<u8> {
    use std::io::{Read, Write};
    let mut a = zip::ZipArchive::new(Cursor::new(bytes)).unwrap();
    let mut z = zip::ZipWriter::new(Cursor::new(vec![]));
    for i in 0..a.len() {
        let mut f = a.by_index(i).unwrap();
        let name = f.name().unwrap().into_owned();
        let mut v = vec![];
        f.read_to_end(&mut v).unwrap();
        if let Some(v) = edit(&name, v) {
            z.start_file(name, zip::write::SimpleFileOptions::default()).unwrap();
            z.write_all(&v).unwrap();
        }
    }
    z.finish().unwrap().into_inner()
}
#[test]
fn round_trip_is_exact_and_deterministic() {
    let p = sample(true);
    let b = save_bytes(&p).unwrap();
    let l = load_bytes(&b).unwrap();
    assert_eq!(l.project, p);
    assert_eq!(l.project.plan_hash(), p.plan_hash());
    assert!(l.warnings.is_empty());
    assert_eq!(save_bytes(&p).unwrap(), b);
}
#[test]
fn saving_keeps_the_previous_version() {
    let d = tempfile::tempdir().unwrap();
    let f = d.path().join("job.taglio");
    let mut p = sample(false);
    save(&f, &p).unwrap();
    let first = std::fs::read(&f).unwrap();
    p.name = "second".into();
    save(&f, &p).unwrap();
    assert_eq!(std::fs::read(d.path().join("job.taglio.bak")).unwrap(), first);
    assert_eq!(load(&f).unwrap().project.name, "second");
    assert_eq!(std::fs::read_dir(d.path()).unwrap().count(), 2, "no temporary files are left");
}
#[test]
fn a_failed_save_leaves_the_file_alone() {
    let d = tempfile::tempdir().unwrap();
    let f = d.path().join("job.taglio");
    let mut p = sample(false);
    save(&f, &p).unwrap();
    let before = std::fs::read(&f).unwrap();
    p.workspace.0 = f64::NAN;
    assert!(matches!(save(&f, &p), Err(IoError::Invalid(m)) if m.contains("invalid number")));
    p.workspace.0 = 1.;
    assert!(matches!(save_with(&f, &p, &mut |x| x < 0.2), Err(IoError::Cancelled)));
    assert_eq!(std::fs::read(&f).unwrap(), before);
    assert_eq!(std::fs::read_dir(d.path()).unwrap().count(), 1);
    assert!(matches!(save(&d.path().join("no/such/dir/x.taglio"), &p), Err(IoError::File { .. })));
}
#[test]
fn deep_groups_survive_and_absurd_ones_are_refused() {
    let nest = |n: usize| {
        let mut p = Project::new(10., 10.);
        let mut s = Shape::new(ShapeKind::Rect { width: 1., height: 1., radius: 0. }, None);
        for _ in 0..n {
            s = Shape::new(ShapeKind::Group { children: vec![Arc::new(s)] }, None);
        }
        p.shapes.push(Arc::new(s));
        p
    };
    let p = nest(150);
    assert_eq!(load_bytes(&save_bytes(&p).unwrap()).unwrap().project, p);
    assert!(matches!(save_bytes(&nest(400)), Err(IoError::TooLarge(_))));
}
#[test]
fn missing_and_changed_resources_are_reported_and_relinked() {
    let p = sample(true);
    let id = *p.resources.keys().next().unwrap();
    let b = save_bytes(&p).unwrap();
    for (damaged, word) in [
        (repack(&b, |n, v| (!n.starts_with("resources/")).then_some(v)), "missing"),
        (repack(&b, |n, v| Some(if n.starts_with("resources/") { vec![1, 2] } else { v })), "checksum"),
    ] {
        let mut l = load_bytes(&damaged).unwrap();
        assert!(has(&l.warnings, word), "{:?}", l.warnings);
        assert_eq!(l.project.missing_resources().len(), 1);
        assert!(relink(&mut l.project, id, png(6, 4)).unwrap(), "same content");
        assert_eq!(l.project, p);
        assert!(!relink(&mut l.project, id, png(2, 2)).unwrap(), "other content is accepted but reported");
        assert!(relink(&mut l.project, id, vec![]).is_err());
        assert!(relink(&mut l.project, ResourceId::new(), vec![1]).is_err());
    }
}
#[test]
fn newer_files_are_refused() {
    let b = save_bytes(&sample(false)).unwrap();
    let newer =
        repack(&b, |n, v| Some(if n == "manifest.json" { br#"{"format":"taglio-project","schema":7,"extra":[]}"#.to_vec() } else { v }));
    let e = load_bytes(&newer).unwrap_err();
    assert!(matches!(e, IoError::NewerVersion { found: 7, supported: 1 }));
    assert!(e.to_string().contains("Update Taglio"));
    let foreign = repack(&b, |n, v| Some(if n == "manifest.json" { br#"{"format":"other","schema":1}"#.to_vec() } else { v }));
    assert!(matches!(load_bytes(&foreign), Err(IoError::Malformed { .. })));
    let none = repack(&b, |n, v| (n != "project.json").then_some(v));
    assert!(matches!(load_bytes(&none), Err(IoError::Malformed { .. })));
}
#[test]
fn schema_0_is_upgraded() {
    // The pre-release layout, derived from a current project.
    let p = sample(false);
    let old = repack(&save_bytes(&p).unwrap(), |n, v| {
        Some(match n {
            "manifest.json" => br#"{"format":"taglio-project","schema":0}"#.to_vec(),
            "project.json" => {
                let mut v: serde_json::Value = serde_json::from_slice(&v).unwrap();
                v["workspace"] = serde_json::json!({"width": 300.0, "height": 200.0});
                v["schema"] = 0.into();
                for o in v["operations"].as_array_mut().unwrap() {
                    let mut layers = o.as_object_mut().unwrap().remove("layers").unwrap();
                    o["settings"] = layers[0].take();
                }
                serde_json::to_vec(&v).unwrap()
            }
            _ => v,
        })
    });
    let l = load_bytes(&old).unwrap();
    assert_eq!(l.project, p);
    assert!(has(&l.warnings, "upgraded from file schema 0"));
    let mut bad = serde_json::json!({"workspace": {"width": 1.0}});
    assert!(migrate(&mut bad, 0).unwrap_err().to_string().contains("workspace.height"));
}
#[test]
fn autosave_keeps_a_limited_history_and_never_touches_the_original() {
    let d = tempfile::tempdir().unwrap();
    let original = d.path().join("job.taglio");
    let mut p = sample(false);
    save(&original, &p).unwrap();
    let before = std::fs::read(&original).unwrap();
    // Even when both live in the same folder.
    let a = Autosave::new(d.path(), 3);
    for t in [5, 1000, 20, 3000, 4000] {
        p.name = format!("at {t}");
        a.snapshot(&p, Some(&original), t).unwrap();
    }
    let other = Project::new(1., 1.);
    a.snapshot(&other, None, 10).unwrap();
    let l = a.list().unwrap();
    assert_eq!(l.iter().map(|r| r.saved_at_ms).collect::<Vec<_>>(), [4000, 3000, 1000, 10]);
    assert_eq!((l[0].original.as_ref(), l[0].name.as_str(), l[0].project), (Some(&original), "at 4000", p.id));
    assert_eq!(l[3].original, None);
    assert_eq!(load(&l[0].path).unwrap().project, p);
    assert_eq!(std::fs::read(&original).unwrap(), before);
    assert!(a.remove(&original).is_err());
    assert!(original.exists());
    // A damaged snapshot is not offered.
    std::fs::write(&l[0].path, b"PK").unwrap();
    assert_eq!(a.list().unwrap().len(), 3);
    a.remove(&l[1].path).unwrap();
    a.clear(p.id).unwrap();
    assert_eq!(a.list().unwrap().len(), 1);
    assert!(Autosave::new(d.path().join("none"), 1).list().unwrap().is_empty());
}
