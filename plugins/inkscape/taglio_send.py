#!/usr/bin/env python3
"""Inkscape extension that hands the drawing or the selected objects to a running Taglio.

It uses the bridge described in docs/integration-bridge.md, which only listens on this computer and
can only ask Taglio to import a file.
"""
import copy
import json
import os
import socket
import sys
import tempfile
import time
from pathlib import Path

import inkex
from inkex import command

KEEP_DAYS = 2


def info_file():
    """Where Taglio keeps the access data; the same rules as in crates/taglio-library/src/store.rs."""
    home = Path.home()
    if sys.platform == "win32":
        return Path(os.environ.get("LOCALAPPDATA", home / "AppData/Local")) / "Taglio/data/bridge.json"
    if sys.platform == "darwin":
        return home / "Library/Application Support/Taglio/data/bridge.json"
    return Path(os.environ.get("XDG_DATA_HOME") or home / ".local/share") / "taglio/bridge.json"


def send(info, path):
    """Raises OSError, ValueError or KeyError if Taglio is not there or refuses the file."""
    data = json.loads(info.read_text("utf-8"))
    if data["protocol"] != 1:
        raise ValueError("this Taglio needs a newer extension")
    request = {"token": data["token"], "id": 1, "type": "import_file", "path": str(path)}
    with socket.create_connection(("127.0.0.1", data["port"]), 5) as s:
        s.settimeout(15)
        s.sendall((json.dumps(request) + "\n").encode("utf-8"))
        answer = json.loads(s.makefile(encoding="utf-8").readline() or "{}")
    if not answer.get("ok"):
        raise ValueError(answer.get("message") or "no answer")


def outbox():
    """Taglio reads the file after it has answered, so files are removed by a later run."""
    d = Path(tempfile.gettempdir()) / "taglio-inkscape"
    d.mkdir(mode=0o700, exist_ok=True)
    for f in d.glob("inkscape-*.svg"):
        try:
            if time.time() - f.stat().st_mtime > KEEP_DAYS * 86400:
                f.unlink()
        except OSError:
            pass
    return d


class Send(inkex.EffectExtension):
    def add_arguments(self, pars):
        pars.add_argument("--outline", type=inkex.Boolean, default=True)
        pars.add_argument("--info", default="")

    def picture(self):
        doc = copy.deepcopy(self.document)
        chosen = {e.get("id") for e in self.svg.selection}
        if chosen:
            prune(doc.getroot(), chosen)
        return doc

    def effect(self):
        info = Path(self.options.info) if self.options.info else info_file()
        if not info.is_file():
            raise inkex.AbortExtension(
                "Taglio does not accept files at the moment. Start it and switch on "
                '"Accept files from other programs" in its settings under Other programs.'
            )
        folder = outbox()
        fd, name = tempfile.mkstemp(".svg", "inkscape-", folder)
        with os.fdopen(fd, "wb") as f:
            self.picture().write(f, encoding="utf-8", xml_declaration=True)
        target = Path(name)
        if self.options.outline:
            plain = target.with_name(target.stem + "-paths.svg")
            command.inkscape(
                str(target), "--export-text-to-path", "--export-plain-svg", export_type="svg", export_filename=str(plain)
            )
            target.unlink()
            target = plain
        try:
            send(info, target.resolve())
        except (OSError, ValueError, KeyError) as e:
            target.unlink(missing_ok=True)
            raise inkex.AbortExtension(f"Taglio did not take the drawing: {e}")


def prune(node, chosen):
    """Removes what is not chosen, but keeps groups around it, definitions and styles."""
    for child in list(node):
        if not isinstance(child, inkex.ShapeElement) or child.get("id") in chosen:
            continue
        if any(e.get("id") in chosen for e in child.iterdescendants() if isinstance(e.tag, str)):
            prune(child, chosen)
        else:
            node.remove(child)


if __name__ == "__main__":
    Send().run()
