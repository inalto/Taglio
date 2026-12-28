# Installs Taglio for the current user, without administrator rights.
# -Remove deletes the program; projects and settings stay. -Target chooses another folder.
param([switch]$Remove, [string]$Target = (Join-Path $env:LOCALAPPDATA 'Programs\Taglio'))
$ErrorActionPreference = 'Stop'
$classes = 'HKCU:\Software\Classes'
$uninstall = 'HKCU:\Software\Microsoft\Windows\CurrentVersion\Uninstall\Taglio'
$link = Join-Path ([Environment]::GetFolderPath('Programs')) 'Taglio.lnk'
$items = 'taglio.exe', 'taglio-sim.exe', 'taglio.ico', 'samples', 'docs', 'plugins', 'LICENSE-MIT', 'LICENSE-APACHE', 'CHANGELOG.md', 'install.ps1'

$exe = Join-Path $Target 'taglio.exe'
$running = Get-Process taglio -ErrorAction SilentlyContinue | Where-Object { $_.Path -eq $exe }
if ($running) { throw 'Taglio is running. Close it first.' }

if ($Remove) {
    # Only what this script installed; anything else in the folder stays.
    foreach ($i in $items) { Remove-Item -Recurse -Force (Join-Path $Target $i) -ErrorAction SilentlyContinue }
    if ((Test-Path $Target) -and -not (Get-ChildItem $Target -Force)) { Remove-Item $Target }
    Remove-Item $link -ErrorAction SilentlyContinue
    foreach ($k in "$classes\Taglio.Project", $uninstall) { if (Test-Path $k) { Remove-Item -Recurse $k } }
    $ext = "$classes\.taglio"
    if ((Test-Path $ext) -and (Get-Item $ext).GetValue('') -eq 'Taglio.Project') { Remove-Item -Recurse $ext }
    Write-Output 'Taglio was removed. Your projects and settings are still there.'
    exit 0
}

New-Item -ItemType Directory -Force $Target | Out-Null
foreach ($i in $items) {
    $from = Join-Path $PSScriptRoot $i
    $to = Join-Path $Target $i
    if (Test-Path $to) { Remove-Item -Recurse -Force $to }
    Copy-Item -Recurse $from $to
}
$s = (New-Object -ComObject WScript.Shell).CreateShortcut($link)
$s.TargetPath = $exe
$s.IconLocation = Join-Path $Target 'taglio.ico'
$s.Save()

function Set-Key($path, $value) { New-Item -Force $path | Out-Null; Set-Item $path $value }
Set-Key "$classes\.taglio" 'Taglio.Project'
Set-Key "$classes\Taglio.Project" 'Taglio project'
Set-Key "$classes\Taglio.Project\DefaultIcon" (Join-Path $Target 'taglio.ico')
Set-Key "$classes\Taglio.Project\shell\open\command" "`"$exe`" `"%1`""

New-Item -Force $uninstall | Out-Null
$ps = "powershell -NoProfile -ExecutionPolicy Bypass -File `"$(Join-Path $Target 'install.ps1')`" -Remove -Target `"$Target`""
@{ DisplayName = 'Taglio'; DisplayVersion = '@VERSION@'; DisplayIcon = (Join-Path $Target 'taglio.ico'); InstallLocation = $Target; UninstallString = $ps }.GetEnumerator() |
    ForEach-Object { New-ItemProperty $uninstall -Name $_.Key -Value $_.Value | Out-Null }
foreach ($n in 'NoModify', 'NoRepair') { New-ItemProperty $uninstall -Name $n -Value 1 -PropertyType DWord | Out-Null }
Write-Output "Installed: $exe"
