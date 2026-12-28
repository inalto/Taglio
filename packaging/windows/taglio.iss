; Inno Setup 6 script. Run build.ps1 first, then: iscc packaging\windows\taglio.iss
#define Version "0.1.0"
#define Source "..\..\dist\taglio-" + Version + "-windows-x86_64"
[Setup]
AppId=Taglio
AppName=Taglio
AppVersion={#Version}
DefaultDirName={autopf}\Taglio
PrivilegesRequired=lowest
ArchitecturesAllowed=x64compatible
ArchitecturesInstallIn64BitMode=x64compatible
OutputDir=..\..\dist
OutputBaseFilename=taglio-{#Version}-setup
SetupIconFile={#Source}\taglio.ico
UninstallDisplayIcon={app}\taglio.ico
ChangesAssociations=yes
[Languages]
Name: "en"; MessagesFile: "compiler:Default.isl"
Name: "it"; MessagesFile: "compiler:Languages\Italian.isl"
[Files]
Source: "{#Source}\*"; DestDir: "{app}"; Excludes: "install.cmd,install.ps1"; Flags: recursesubdirs ignoreversion
[Icons]
Name: "{autoprograms}\Taglio"; Filename: "{app}\taglio.exe"; IconFilename: "{app}\taglio.ico"
[Registry]
Root: HKA; Subkey: "Software\Classes\.taglio"; ValueType: string; ValueData: "Taglio.Project"; Flags: uninsdeletevalue
Root: HKA; Subkey: "Software\Classes\Taglio.Project"; ValueType: string; ValueData: "Taglio project"; Flags: uninsdeletekey
Root: HKA; Subkey: "Software\Classes\Taglio.Project\DefaultIcon"; ValueType: string; ValueData: "{app}\taglio.ico"
Root: HKA; Subkey: "Software\Classes\Taglio.Project\shell\open\command"; ValueType: string; ValueData: """{app}\taglio.exe"" ""%1"""
