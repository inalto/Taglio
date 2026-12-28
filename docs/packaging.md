# Packaging

Each script builds the release programs and writes to `dist`. Build on the system you package for.

| System | Command | Result |
| --- | --- | --- |
| Windows | `powershell -ExecutionPolicy Bypass -File packaging\windows\build.ps1` | ZIP; `install.cmd` inside installs for the current user, `install.cmd -Remove` removes |
| Windows, setup program | then `iscc packaging\windows\taglio.iss` (Inno Setup 6) | `taglio-<version>-setup.exe`. This script was never run: Inno Setup was not available |
| macOS | `sh packaging/macos/build.sh` | DMG for the processor of the build machine |
| Linux | `sh packaging/linux/build.sh` | `tar.gz`; `install.sh` inside installs for the current user, `--remove` removes |

Nothing is signed with a certificate. Windows SmartScreen and macOS Gatekeeper therefore warn about downloaded copies.
Before you publish, sign with your own certificates (see the comments in the scripts).

The Linux program needs at least the glibc of the build system, a Vulkan or OpenGL ES driver, and X11 or Wayland
with `libxkbcommon` (for X11 also `libxkbcommon-x11` and `libX11`). Every desktop system has them; `install.sh` names what is missing.
Serial ports need membership in the group `dialout` (Debian, Ubuntu, Fedora) or `uucp` (Arch).

A file `portable.txt` beside the program turns on portable mode: settings then go to the folder `taglio-data` next to it. Removing the program never
removes projects or settings.
