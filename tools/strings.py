"""Collects the interface texts from the source and keeps the English catalogue complete.

    python tools/strings.py            write missing and changed texts to en.ftl, list what Italian lacks
    python tools/strings.py --check    change nothing; exit code 1 if something is missing
"""
import pathlib
import re
import sys

ROOT = pathlib.Path(__file__).resolve().parent.parent
CAT = ROOT / "crates/taglio-library/i18n"
MARK = "\n## Interface (collected by tools/strings.py)\n"


def texts():
    out, clash = {}, []

    def put(k, v):
        v = re.sub(r"\\\n\s*", "", v).replace('\\"', '"').replace("\\n", "\n").replace("\\\\", "\\")
        if out.setdefault(k, v) != v:
            clash.append((k, out[k], v))

    for f in sorted((ROOT / "crates/taglio-app/src").glob("*.rs")):
        s = f.read_text(encoding="utf8")
        s = re.split(r"#\[cfg\(test\)\]", s)[0]
        for m in re.finditer(r'\b(?:tr|msg)\(\s*"([a-z0-9-]+)",\s*"((?:[^"\\]|\\.|\\\n)*)"', s):
            put(m[1], m[2])
        # Tables of commands, tools, panels and form fields: a key followed by its English text.
        for m in re.finditer(r'"([a-z][a-z0-9-]*)",\s*"([A-Z(][^"\\]*)"', s):
            put(m[1], m[2])
    return out, clash


def parse(p):
    return {m[1]: m[2] for m in re.finditer(r"^([a-z0-9-]+) = (.*)$", p.read_text(encoding="utf8"), re.M)}


def main():
    want, clash = texts()
    en, it = parse(CAT / "en.ftl"), parse(CAT / "it.ftl")
    changed = {k: v for k, v in want.items() if en.get(k) != v.replace("\n", "\\n")}
    lacking = {k: v for k, v in want.items() if k not in it}
    for c in clash:
        print("two texts for one key:", c)
    if "--check" in sys.argv:
        for k in changed:
            print("en.ftl:", k)
        for k in lacking:
            print("it.ftl:", k)
        sys.exit(bool(clash or changed or lacking))
    p = CAT / "en.ftl"
    s = p.read_text(encoding="utf8")
    head, _, tail = s.partition(MARK)
    ours = {k: v for k, v in want.items() if not re.search(rf"^{re.escape(k)} = ", head, re.M)}
    for k in want.keys() - ours.keys():
        head = re.sub(rf"^{re.escape(k)} = .*$", lambda _: f"{k} = {want[k]}", head, flags=re.M)
    p.write_text(head.rstrip() + "\n" + MARK + "".join(f"{k} = {v}\n" for k, v in sorted(ours.items())), encoding="utf8", newline="\n")
    print(f"{len(want)} texts, {len(changed)} changed, {len(lacking)} not in Italian")


if __name__ == "__main__":
    main()
