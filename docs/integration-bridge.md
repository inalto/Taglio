# Integration bridge

Lets a drawing program on the same computer hand a file to a running Taglio. It is off until the user turns it on
under Settings > Other programs. The [plugins](../plugins/README.md) folder has an extension for Inkscape
and an untested macro for CorelDRAW; this page is what the author of another one needs.

The simplest way is the command `taglio --send FILE`: it passes the file to the running Taglio and ends with code 0,
or with 1 if Taglio is not running, does not accept files or refuses this one.

A plug-in should export the selection or all pages as SVG (or PDF), with text converted to curves and images kept with
their transparency, wait until the file is complete, and then send `import_file`.

## Protocol for plug-in authors (version 1)

1. While the bridge is switched on, Taglio writes a small JSON file (`bridge.json` in its data
   folder) that only the current user can read:
   `{"protocol":1,"port":49321,"token":"<text>","pid":1234}`. Port and token change with every
   start. The file is removed when the bridge stops; after a crash it may be stale, and then the
   connection is refused.
2. Connect with TCP to `127.0.0.1:<port>`. Taglio never listens on other interfaces.
3. Send one JSON object per line (UTF-8, `\n` at the end, at most 64 KiB) and read one line of
   JSON per request, in the same order:

```text
-> {"token":"<text>","id":1,"type":"ping"}
<- {"id":1,"ok":true,"protocol":1,"app":"Taglio"}
-> {"token":"<text>","id":2,"type":"import_file","path":"/home/me/box.svg"}
<- {"id":2,"ok":true}
<- {"id":2,"ok":false,"error":"not_found","message":"the file does not exist"}
```

`id` is an optional number that is sent back. `path` must be absolute and point to an existing
regular file with an accepted extension; write the file completely before the request. `ok` for
`import_file` means that Taglio took the request, not that the import has finished: the user may
still see a dialog.

Errors: `unauthorized` and `bad_request` (the connection is closed), `rate_limited`, `bad_path`,
`not_found`, `bad_extension`, `too_large`, `busy`, `unknown_type`.

The bridge can only ask Taglio to import a file. It cannot start a job or move a machine.

## Example (Python)

```python
import json, pathlib, socket, sys

info = json.loads(pathlib.Path(sys.argv[1]).read_text())      # bridge.json
file = str(pathlib.Path(sys.argv[2]).resolve())
with socket.create_connection(("127.0.0.1", info["port"]), 5) as s:
    s.sendall((json.dumps({"token": info["token"], "id": 1, "type": "import_file", "path": file}) + "\n").encode())
    print(s.makefile().readline())
```
