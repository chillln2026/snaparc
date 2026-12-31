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
Name: "chinesesimplified"; MessagesFile: "compiler:Default.isl,ChineseSimplified.isl"

[Tasks]
Name: "contextmenu"; Description: "注册 Windows 10 一级置顶「一键解压 (SnapArc)」右键菜单（推荐）"; GroupDescription: "Windows 10 系统集成："
Name: "associations"; Description: "关联常见压缩包格式（.zip / .7z / .rar / .tar / .gz / .zst）"; GroupDescription: "Windows 10 系统集成："
Name: "desktopicon"; Description: "创建桌面快捷方式"; GroupDescription: "附加任务："; Flags: unchecked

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
Filename: "{app}\snaparc.exe"; Description: "立即启动 SnapArc"; Flags: nowait postinstall skipifsilent

[UninstallRun]
Filename: "{app}\snaparc.exe"; Parameters: "--unregister-shell"; RunOnceId: "SnapArcUnregisterShell"; Flags: runhidden waituntilterminated
