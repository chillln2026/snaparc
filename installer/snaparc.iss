; SnapArc Windows 10 (x64) Installer Script (Inno Setup 6)
; Compiles SnapArc single-file executable into a lightweight native Windows 10 installer
; with optional HKCU Level-1 "一键解压" context menu & file association registration.

#ifndef AppVersion
  #define AppVersion "0.1.0"
#endif

#ifndef SourceExe
  #define SourceExe "..\target\x86_64-pc-windows-msvc\release\snaparc.exe"
#endif

#ifndef OutputDir
  #define OutputDir "..\dist"
#endif

#ifndef OutputBaseName
  #define OutputBaseName "SnapArc-v" + AppVersion + "-win64-setup"
#endif

[Setup]
AppId={{9E5A3D61-4C2B-4B9E-8F14-3B2E94A7D6C2}
AppName=SnapArc
AppVersion={#AppVersion}
AppVerName=SnapArc {#AppVersion}
AppPublisher=chillln2026
AppPublisherURL=https://github.com/chillln2026/snaparc
AppSupportURL=https://github.com/chillln2026/snaparc/issues
DefaultDirName={autopf}\SnapArc
DefaultGroupName=SnapArc
DisableProgramGroupPage=yes
PrivilegesRequired=lowest
PrivilegesRequiredOverridesAllowed=dialog
ArchitecturesAllowed=x64compatible
ArchitecturesInstallIn64BitMode=x64compatible
MinVersion=10.0
WizardStyle=modern
SetupIconFile=..\assets\icon\snaparc.ico
UninstallDisplayIcon={app}\snaparc.exe
UninstallDisplayName=SnapArc {#AppVersion}
Compression=lzma2/ultra64
SolidCompression=yes
OutputDir={#OutputDir}
OutputBaseFilename={#OutputBaseName}
ChangesAssociations=yes
CloseApplications=yes
RestartApplications=no
LicenseFile=..\LICENSE-MIT

[Languages]
Name: "english"; MessagesFile: "compiler:Default.isl"

[Tasks]
Name: "contextmenu"; Description: "Register Windows 10 Level-1 '一键解压 (SnapArc)' right-click menu (Recommended)"; GroupDescription: "Windows 10 Integration:"
Name: "associations"; Description: "Associate common archive formats (.zip, .7z, .rar, .tar, .gz, .zst)"; GroupDescription: "Windows 10 Integration:"
Name: "desktopicon"; Description: "Create a desktop shortcut"; GroupDescription: "Additional Icons:"; Flags: unchecked

[Files]
Source: "{#SourceExe}"; DestDir: "{app}"; DestName: "snaparc.exe"; Flags: ignoreversion
Source: "..\LICENSE-MIT"; DestDir: "{app}"; Flags: ignoreversion
Source: "..\LICENSE-APACHE"; DestDir: "{app}"; Flags: ignoreversion
Source: "..\LICENSE-UNRAR"; DestDir: "{app}"; Flags: ignoreversion

[Icons]
Name: "{autoprograms}\SnapArc"; Filename: "{app}\snaparc.exe"
Name: "{autodesktop}\SnapArc"; Filename: "{app}\snaparc.exe"; Tasks: desktopicon

[Run]
Filename: "{app}\snaparc.exe"; Parameters: "--register-context-menu"; Tasks: contextmenu; Flags: runhidden waituntilterminated
Filename: "{app}\snaparc.exe"; Parameters: "--register-assoc"; Tasks: associations; Flags: runhidden waituntilterminated
Filename: "{app}\snaparc.exe"; Description: "Launch SnapArc"; Flags: nowait postinstall skipifsilent

[UninstallRun]
Filename: "{app}\snaparc.exe"; Parameters: "--unregister-shell"; RunOnceId: "SnapArcUnregisterShell"; Flags: runhidden waituntilterminated
