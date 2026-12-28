# Makes dist\taglio-<version>-windows-x86_64.zip with the program, the samples and a per-user installer.
# With Inno Setup 6 installed, "iscc packaging\windows\taglio.iss" then makes a normal setup program.
# The files are not signed: Windows SmartScreen warns until you sign them with your own certificate.
param([string[]]$CargoArgs = @())
$ErrorActionPreference = 'Stop'
Set-Location (Join-Path $PSScriptRoot '..\..')
$version = [regex]::Match((Get-Content Cargo.toml -Raw), '(?m)^version = "(.+?)"').Groups[1].Value
# With the C runtime inside, no redistributable has to be installed first.
$env:RUSTFLAGS = '-C target-feature=+crt-static'
cargo build --release --locked -p taglio-app -p taglio-device @CargoArgs
if ($LASTEXITCODE) { throw 'The build failed.' }
$target = if ($env:CARGO_TARGET_DIR) { $env:CARGO_TARGET_DIR } else { 'target' }
$bin = Join-Path $target 'release'
$name = "taglio-$version-windows-x86_64"
$out = Join-Path 'dist' $name
if (Test-Path $out) { Remove-Item -Recurse -Force $out }
New-Item -ItemType Directory -Force $out | Out-Null
Copy-Item (Join-Path $bin 'taglio.exe'), (Join-Path $bin 'taglio-sim.exe'), 'LICENSE-MIT', 'LICENSE-APACHE', 'CHANGELOG.md', 'packaging\windows\install.cmd' $out
Copy-Item -Recurse samples, docs, plugins $out
(Get-Content 'packaging\windows\install.ps1' -Raw).Replace('@VERSION@', $version) | Set-Content -Encoding utf8 (Join-Path $out 'install.ps1')

# An .ico file is a small header in front of a PNG picture.
$png = Join-Path (Resolve-Path $out) 'icon.png'
Start-Process -Wait -NoNewWindow (Join-Path $bin 'taglio.exe') -ArgumentList '--write-icon', "`"$png`"", '256'
$data = [IO.File]::ReadAllBytes($png)
$head = [byte[]](0, 0, 1, 0, 1, 0, 0, 0, 0, 0, 1, 0, 32, 0) + [BitConverter]::GetBytes([uint32]$data.Length) + [BitConverter]::GetBytes([uint32]22)
[IO.File]::WriteAllBytes((Join-Path (Resolve-Path $out) 'taglio.ico'), [byte[]]($head + $data))
Remove-Item $png
Compress-Archive -Force $out "dist\$name.zip"
Write-Output "dist\$name.zip"
