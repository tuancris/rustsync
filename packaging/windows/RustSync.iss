#ifndef AppVersion
  #define AppVersion "0.1.5"
#endif
[Setup]
AppId=org.rustsync.desktop
AppName=RustSync
AppVersion={#AppVersion}
DefaultDirName={localappdata}\Programs\RustSync
DisableProgramGroupPage=yes
PrivilegesRequired=lowest
ArchitecturesAllowed=x64compatible
ArchitecturesInstallIn64BitMode=x64compatible
OutputDir=..\..\dist
OutputBaseFilename=rustsync-windows-x64-setup
SetupIconFile=rustsync.ico
Compression=lzma2
SolidCompression=yes
CloseApplications=yes
UninstallDisplayIcon={app}\rustsync.exe
[Files]
Source: "{#AppBinary}"; DestDir: "{app}"; DestName: "rustsync.exe"; Flags: ignoreversion
[Icons]
Name: "{autoprograms}\RustSync"; Filename: "{app}\rustsync.exe"
[Tasks]
Name: "autostart"; Description: "Start RustSync when I sign in"; Flags: unchecked
[Registry]
Root: HKCU; Subkey: "Software\Microsoft\Windows\CurrentVersion\Run"; ValueType: string; ValueName: "RustSync"; ValueData: """{app}\rustsync.exe"" --tray"; Tasks: autostart; Flags: uninsdeletevalue
[Run]
Filename: "{app}\rustsync.exe"; Description: "Open RustSync"; Flags: nowait postinstall skipifsilent
; Silent self-update: reopen the app after the installer replaces it.
Filename: "{app}\rustsync.exe"; Flags: nowait; Check: WizardSilent
