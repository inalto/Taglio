"""Independent validation of exported files. Python standard library only.

usage: independent_check.py svg FILE WIDTH_MM HEIGHT_MM | native FILE SHAPES
"""
import base64, hashlib, json, re, sys, xml.etree.ElementTree as ET, zipfile

SVG = "{http://www.w3.org/2000/svg}"
HREF = "{http://www.w3.org/1999/xlink}href"
ARGS = {"M": 2, "L": 2, "C": 6, "A": 7, "Z": 0}


def path_box(d):
    """Bounds of the end points; fails on anything outside the expected grammar."""
    xs, ys = [], []
    for cmd, rest in re.findall(r"([A-Za-z])([^A-Za-z]*)", d):
        v = [float(n) for n in rest.split()]
        assert cmd in ARGS and len(v) == ARGS[cmd], f"bad segment {cmd}{rest}"
        if v:
            xs.append(v[-2])
            ys.append(v[-1])
    return min(xs), min(ys), max(xs), max(ys)


def svg(name, width, height):
    root = ET.parse(name).getroot()
    assert root.tag == SVG + "svg"
    assert abs(float(root.get("width").removesuffix("mm")) - width) < 1e-6
    assert abs(float(root.get("height").removesuffix("mm")) - height) < 1e-6
    box = [float(v) for v in root.get("viewBox").split()]
    assert box == [0, 0, width, height], box
    ids = [e.get("id") for e in root.iter() if e.get("id")]
    assert len(ids) == len(set(ids)), "duplicate ids"
    paths = list(root.iter(SVG + "path"))
    assert paths
    for p in paths:
        assert re.fullmatch(r"#[0-9a-f]{6}|none", p.get("stroke")) and re.fullmatch(r"#[0-9a-f]{6}|none", p.get("fill"))
        x0, y0, x1, y1 = path_box(p.get("d"))
        assert -1e-6 <= x0 <= x1 <= width + 1e-6 and -1e-6 <= y0 <= y1 <= height + 1e-6
    for i in root.iter(SVG + "image"):
        head, data = i.get(HREF).split(",", 1)
        raw = base64.b64decode(data, validate=True)
        assert head == "data:image/png;base64" and raw.startswith(b"\x89PNG\r\n\x1a\n")
    print("svg ok", len(paths))


def native(name, shapes):
    with zipfile.ZipFile(name) as z:
        assert z.testzip() is None
        manifest = json.loads(z.read("manifest.json"))
        assert manifest["format"] == "taglio-project" and manifest["schema"] == 1
        project = json.loads(z.read("project.json"))
        assert len(project["shapes"]) == shapes
        for key, r in project["resources"].items():
            assert hashlib.sha256(z.read("resources/" + key)).hexdigest() == r["sha256"]
    print("native ok")


if sys.argv[1] == "svg":
    svg(sys.argv[2], float(sys.argv[3]), float(sys.argv[4]))
else:
    native(sys.argv[2], int(sys.argv[3]))
