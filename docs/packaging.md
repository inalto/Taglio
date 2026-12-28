# Packaging

Each script builds the release programs and writes to `dist`. Build on the system you package for.

| System | Command | Result |
| --- | --- | --- |
| Windows | `powershell -ExecutionPolicy Bypass -File packaging\windows\build.ps1` | ZIP; `install.cmd` inside installs for the current user, `install.cmd -Remove` removes |
| Windows, setup program | then `iscc packaging\windows\taglio.iss` (Inno Setup 6) | `taglio-<version>-setup.exe`. Tested with 6.7.3: silent installation for one user, start, removal |
| macOS | `sh packaging/macos/build.sh` | DMG for the processor of the build machine |
| Linux | `sh packaging/linux/build.sh` | `tar.gz`; `install.sh` inside installs for the current user, `--remove` removes |

By default nothing is signed with a certificate, so Windows SmartScreen and macOS Gatekeeper warn about downloaded copies.

**macOS:** with a "Developer ID Application" certificate in the keychain run `packaging/macos/sign.sh` on the Mac. Over
SSH use `ssh -t`, because macOS asks for the keychain password. For downloads without a warning Apple must also check the
package: store your account once with `xcrun notarytool store-credentials <profile>` and pass the profile name to
`sign.sh`. **Windows:** sign `taglio.exe`, `taglio-sim.exe` and the setup program with `signtool` and your own certificate.

The Linux program needs at least the glibc of the build system, a Vulkan or OpenGL ES driver, and X11 or Wayland
with `libxkbcommon` (for X11 also `libxkbcommon-x11` and `libX11`). Every desktop system has them; `install.sh` names what is missing.
Serial ports need membership in the group `dialout` (Debian, Ubuntu, Fedora) or `uucp` (Arch).

A file `portable.txt` beside the program turns on portable mode: settings then go to the folder `taglio-data` next to it. Removing the program never
removes projects or settings.
