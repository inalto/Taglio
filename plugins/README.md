# Plug-ins for drawing programs

They hand a drawing to a running Taglio through its [bridge](../docs/integration-bridge.md). First switch on
*Accept files from other programs* in Taglio under Settings > Other programs. A plug-in can only deliver a
file; it cannot start a job or move a machine.

## Inkscape 1.x

Copy the two files in `inkscape` to Inkscape's extension folder (Edit > Preferences > System > User extensions)
and start Inkscape again. The command is *Extensions > Export > Send to Taglio*. It sends the selected objects,
or the whole drawing if nothing is selected.

## CorelDRAW (Windows), not tested

`coreldraw/TaglioSend.bas` was written from the public macro reference and has never run in CorelDRAW. Import it
in the macro editor (File > Import file) and run `SendToTaglio`. Please try it with a copy of your drawing first.
