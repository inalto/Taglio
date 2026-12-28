//! Plug-ins and the command for other programs against the real bridge.
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::Duration;
use taglio_document::shape::{Shape, ShapeKind};
use taglio_library::bridge::{BridgeEvent, BridgeOptions, BridgeServer};

const SVG: &str = r##"<svg xmlns="http://www.w3.org/2000/svg" width="100mm" height="50mm" viewBox="0 0 100 50">
<g id="g"><rect id="a" x="10" y="10" width="20" height="10" fill="none" stroke="#f00"/>
<rect id="b" x="50" y="10" width="20" height="10" fill="none" stroke="#f00"/></g>
<text id="t" x="10" y="40" font-size="8">Taglio</text></svg>"##;

fn inkscape() -> Option<PathBuf> {
    let places = std::env::var_os("TAGLIO_INKSCAPE").map(PathBuf::from).into_iter().chain([
        PathBuf::from("C:/Program Files/Inkscape"),
        PathBuf::from("/usr"),
        PathBuf::from("/Applications/Inkscape.app/Contents/Resources"),
    ]);
    places.into_iter().find(|p| p.join("share/inkscape/extensions/inkex").is_dir())
}
fn received(rx: &std::sync::mpsc::Receiver<BridgeEvent>) -> (usize, bool) {
    let BridgeEvent::ImportFile(p) = rx.recv_timeout(Duration::from_secs(5)).unwrap();
    let i = taglio_io::import(&p, &Default::default(), &mut |_| true).unwrap();
    if p.starts_with(std::env::temp_dir().canonicalize().unwrap_or_default()) || p.starts_with(std::env::temp_dir()) {
        let _ = std::fs::remove_file(p);
    }
    fn count(v: &[std::sync::Arc<Shape>]) -> (usize, bool) {
        v.iter().fold((0, false), |(n, t), s| {
            let (c, u) = if s.children().is_empty() { (1, matches!(s.kind, ShapeKind::Text(_))) } else { count(s.children()) };
            (n + c, t || u)
        })
    }
    count(&i.project.shapes)
}
#[test]
fn send_command() {
    let dir = tempfile::tempdir().unwrap();
    let dirs = taglio_library::store::Dirs::rooted(dir.path().join("t"));
    let file = dir.path().join("a.svg");
    std::fs::write(&file, SVG).unwrap();
    let send = |f: &Path| {
        Command::new(env!("CARGO_BIN_EXE_taglio")).arg("--send").arg(f).arg("--data-dir").arg(dir.path().join("t")).output().unwrap()
    };
    assert_eq!(send(&file).status.code(), Some(1), "nothing listens");
    let (_server, rx) = BridgeServer::start(&dirs.bridge_file(), BridgeOptions::default()).unwrap();
    let o = send(&file);
    assert!(o.status.success(), "{}", String::from_utf8_lossy(&o.stderr));
    assert_eq!(received(&rx).0, 3);
    assert_eq!(send(&dir.path().join("missing.svg")).status.code(), Some(1));
}
#[test]
fn inkscape_extension() {
    let Some(root) = inkscape() else {
        eprintln!("skipped: Inkscape is not installed");
        return;
    };
    let python = [root.join("bin/python.exe"), root.join("bin/python3")].into_iter().find(|p| p.is_file()).unwrap();
    let dir = tempfile::tempdir().unwrap();
    let info = dir.path().join("bridge.json");
    let file = dir.path().join("a.svg");
    std::fs::write(&file, SVG).unwrap();
    let script = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../plugins/inkscape/taglio_send.py");
    let path =
        std::env::join_paths([root.join("bin")].into_iter().chain(std::env::split_paths(&std::env::var_os("PATH").unwrap_or_default())))
            .unwrap();
    let run = |more: &[&str]| {
        Command::new(&python)
            .arg(&script)
            .arg(format!("--info={}", info.display()))
            .args(more)
            .arg(&file)
            .env("PYTHONPATH", root.join("share/inkscape/extensions"))
            .env("PATH", &path)
            .output()
            .unwrap()
    };
    let o = run(&[]);
    assert!(!o.status.success() || !o.stderr.is_empty(), "nothing listens");
    let (_server, rx) = BridgeServer::start(&info, BridgeOptions::default()).unwrap();
    let o = run(&["--outline=true"]);
    assert!(o.status.success(), "{}", String::from_utf8_lossy(&o.stderr));
    let all = received(&rx);
    let one = {
        let o = run(&["--outline=false", "--id=a"]);
        assert!(o.status.success(), "{}", String::from_utf8_lossy(&o.stderr));
        received(&rx)
    };
    // Letters arrive as outlines, and a selected object without its neighbour in the same group.
    assert!(all.0 >= 3 && !all.1, "{all:?}");
    assert_eq!(one, (1, false));
}
