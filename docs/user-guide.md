# Taglio user guide

Taglio prepares drawings and pictures for laser cutters and engravers and controls machines that understand G-code.

**No function of Taglio has been tested on a real laser yet.** Machine control was tested with the built-in simulator only. Use it on a machine only while you stand next to it, with the emergency stop within reach, and begin with a harmless test at low power.

## First steps

- The start dialog asks for a device. Choose the simulator to try everything without a machine.
- Draw with the tools on the left, or import a file with **File → Import**.
- Every shape belongs to an **operation**. An operation has a colour, a mode, a speed and a power. Click a colour at the bottom to assign it to the selected shapes.
- Press **Preview** to see what the laser will do.
- **Laser → Export G-code** writes a file. **Start job** sends the job to the connected machine.

Beginner mode hides rarely used settings. Nothing is lost when you switch it on or off under **Settings → General**.

## Drawing

- Hold Shift to add to the selection or to remove from it. Drag to the right to select what is completely inside, to the left to select what is touched.
- Use the mouse wheel to zoom and the middle button to move the view.
- The node tool moves points and handles. Its help line shows the keys for inserting, deleting, breaking, trimming, extending and aligning nodes.
- The numeric fields under the menu accept calculations and other units, for example `2in + 3`.
- **Restore editable source** brings back text and other sources after converting them to paths.
- **Grid array** and **Circular array** stay editable. Turn them into separate shapes only when you need to.

## Operations

- **Line** follows the contour. **Fill** engraves the inside with lines. **Offset fill** follows the shape inwards. **Image** engraves pictures.
- One operation can have several steps, for example fill first and then line. Each step has its own settings.
- **Kerf offset** moves the cut outwards on outer contours and inwards on holes, so the part keeps its size.
- **Holding tabs** keep parts in place. Set a number, a spacing, or place them with the tab tool.
- The order in which effects are applied is fixed: kerf, start point and direction, tabs, overcut, lead-in and lead-out, passes.

## Text and variable data

Text stays editable. It can be bent, squeezed to a width, or placed on a path. Taglio reports missing fonts and missing characters.

These fields work in text and in codes:

- `{serial:04}`: serial number with four digits
- `{date:%d/%m/%Y}` and `{date+30:%d/%m/%Y}`: date, also shifted by days
- `{time:%H:%M}`: time
- `{csv:Name}`: column of a CSV file

The panel **Variable text** shows the values of the next parts. The counter moves on only after a job has really finished, not after a cancelled or failed one.

## Pictures

The original picture is never changed. Brightness, contrast, gamma, sharpening, dithering, crop and mask can be adjusted at any time. **Trace image** turns a picture into vectors.

## Preview

Move the slider or press play. The colours show the power or the operation. The time is an **estimate** calculated from the speeds and the acceleration of the device profile. It is not a measurement.

Problems are listed next to the picture. A job with errors cannot be started.

## Machine

- **Connect** opens the connection. Boards such as Arduino restart when that happens.
- Home the machine before you use absolute coordinates.
- **Frame** moves around the job with the beam off.
- **Start from** decides where the job begins: at its absolute place, at the current position, or at the origin that you stored.
- **Pause** stops the motion and turns the beam off. **Stop** ends the job at once. The software stop does not replace the emergency stop of the machine.
- After an alarm, a lost connection or an unexpected restart Taglio does not continue. You have to check the machine and confirm its position.

Everything that involves the simulator is marked **SIMULATOR**.

## Camera, print and cut

The camera panel guides through the lens calibration and the alignment with the machine. A calibration belongs to one camera and one resolution; Taglio warns when they no longer match.

For **print and cut**, print the drawing with two marks. Point the laser at each mark and store it. The job is then moved and turned to fit the print.

## Rotary

Enter the diameter of the object. Use **Turn once and back** to check the scale: the object must return to the same place. Do not home the machine while the rotary is connected in place of an axis. The picture at the bottom shows how the artwork lies on the object; drag to turn it.

For a head that marks without moving the object, such as a galvo head that takes G-code, connect the rotary to the Z axis and choose **Z**. A strip is marked under the middle of the lens, then the object turns. The device settings need a Z axis.

## Lens field correction

Lenses of galvo heads bend straight lines. **Laser → Correct the lens field…** opens a pattern of crosses. Mark it, measure where the crosses are, enter the positions and calculate. The correction is then used for every job of this device. Mark the pattern again and measure it before real work. A moving gantry needs no correction.

## Files on the machine

Marlin boards with a memory card can store a job and run it without the computer. The panel **Controller files** writes, starts and deletes files. Only a file written in the same session can be started, because Marlin cannot tell what is in a file. Such a job can be stopped but not paused. If the connection breaks, the machine goes on working: connect again and press **Stop**, or use the emergency stop.

## Other programs

Switch on **Settings → Other programs → Accept files from other programs**. The folder `plugins` has an extension for Inkscape and a macro for CorelDRAW that was never tried.

## Series

The panel **Repeat** marks several parts and waits for a click between them. If the program ends during a series, Taglio asks what happened to the part in progress before it continues. A number is therefore neither skipped nor used twice without your knowledge.

## Your data

- Taglio keeps recovery copies. Find them under **File → Backups and recovery**.
- Settings, devices, materials and libraries can be moved to another computer under **Settings → Backup and exchange**.
- Once a day Taglio asks GitHub for a small file that names the newest version. It sends nothing about you or your work.
  Switch this off under Settings > Updates.

## Updates

When there is a new version, a button appears beside the menus. "Install and restart" downloads it, checks its signature,
asks about unsaved changes, installs it and opens your project again. Nothing is installed while a machine is connected or
another Taglio window is open.

This works for copies installed with the Windows setup program, from the Mac disk image into a folder such as Applications,
or with `install.sh` on Linux. Copies that were only unpacked show a link to the download page instead. Version 0.1.0 has no
updater: install 0.2.0 by hand once.
- **Create support archive** shows every part of the archive before it is saved. It is never sent.

## What is not supported

Controllers with unpublished protocols, such as Ruida, Trocen, TopWisdom, and EZCAD or BSL galvo cards, do not work. They are listed with the reason. LightBurn projects, RD files and similar proprietary formats cannot be opened. Export SVG or DXF from the other program instead.

Game controllers are not supported on Linux.
