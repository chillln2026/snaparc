; SnapArc Windows 10/11 (x64) Installer Script (Inno Setup 6)
; Compiles SnapArc single-file executable into a lightweight native Windows installer
; with smart default install path (non-system fixed drive Program Files\SnapArc first,
; C:\Program Files\SnapArc fallback), automatic previous-install detection, clean-before-install
; upgrades, and strict user settings preservation (`%APPDATA%\SnapArc\config.toml` / `snaparc.toml`).

#ifndef AppVersion
  #define AppVersion "0.1.1"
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
DefaultDirName={code:GetDefaultInstallDir}
UsePreviousAppDir=no
DefaultGroupName=SnapArc
DisableProgramGroupPage=yes
PrivilegesRequired=admin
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
CloseApplicationsFilter=*.exe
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
Filename: "{app}\snaparc.exe"; Parameters: "--register-context-menu"; Tasks: contextmenu; Flags: runhidden waituntilterminated runasoriginaluser
Filename: "{app}\snaparc.exe"; Parameters: "--register-assoc"; Tasks: associations; Flags: runhidden waituntilterminated runasoriginaluser
Filename: "{app}\snaparc.exe"; Description: "立即启动 SnapArc"; Flags: nowait postinstall skipifsilent runasoriginaluser

[UninstallRun]
Filename: "{app}\snaparc.exe"; Parameters: "--unregister-shell"; RunOnceId: "SnapArcUnregisterShell"; Flags: runhidden waituntilterminated

[Code]
const
  DRIVE_FIXED = 3;
  DRIVE_REMOVABLE = 2;
  DRIVE_REMOTE = 4;
  DRIVE_RAMDISK = 6;
  FILE_READ_ONLY_VOLUME = $00080000;
  MIN_FREE_MB = 200;
  INNO_UNINST_KEY = 'Software\Microsoft\Windows\CurrentVersion\Uninstall\{9E5A3D61-4C2B-4B9E-8F14-3B2E94A7D6C2}_is1';
  NSIS_UNINST_KEY = 'Software\Microsoft\Windows\CurrentVersion\Uninstall\SnapArc';

var
  PrevInstallDir: string;
  PrevInstallDetected: Boolean;

function GetDriveTypeW(lpRootPathName: string): UINT;
  external 'GetDriveTypeW@kernel32.dll stdcall';

function GetVolumeInformationW(
  lpRootPathName: string;
  lpVolumeNameBuffer: string;
  nVolumeNameSize: DWORD;
  var lpVolumeSerialNumber: DWORD;
  var lpMaximumComponentLength: DWORD;
  var lpFileSystemFlags: DWORD;
  lpFileSystemNameBuffer: string;
  nFileSystemNameSize: DWORD
): BOOL;
  external 'GetVolumeInformationW@kernel32.dll stdcall';

function NormalizeRegPath(const Raw: string): string;
var
  S: string;
begin
  S := Trim(Raw);
  if (Length(S) >= 2) and (S[1] = '"') and (S[Length(S)] = '"') then
    S := Copy(S, 2, Length(S) - 2);
  S := RemoveBackslashUnlessRoot(S);
  Result := S;
end;

function IsDriveAvailable(const DirPath: string): Boolean;
var
  Root: string;
  DType: UINT;
begin
  Result := False;
  if Length(DirPath) < 3 then
    Exit;
  Root := Copy(DirPath, 1, 3);
  DType := GetDriveTypeW(Root);
  Result := (DType = DRIVE_FIXED) or (DType = DRIVE_REMOVABLE) or
            (DType = DRIVE_REMOTE) or (DType = DRIVE_RAMDISK);
end;

function TryReadInstallLoc(RootKey: Integer; const SubKey, ValueName: string; var OutDir: string): Boolean;
var
  Raw, Clean: string;
begin
  Result := False;
  if RegQueryStringValue(RootKey, SubKey, ValueName, Raw) then
  begin
    Clean := NormalizeRegPath(Raw);
    if (Clean <> '') and IsDriveAvailable(Clean) then
    begin
      OutDir := Clean;
      Result := True;
    end;
  end;
end;

procedure EnsurePrevInstallDetected;
var
  Found: string;
begin
  if PrevInstallDetected then
    Exit;
  PrevInstallDetected := True;
  PrevInstallDir := '';

  // Check HKLM & legacy HKCU across both Inno Setup and NSIS uninstall keys
  if TryReadInstallLoc(HKLM, INNO_UNINST_KEY, 'InstallLocation', Found) or
     TryReadInstallLoc(HKLM, INNO_UNINST_KEY, 'Inno Setup: App Path', Found) or
     TryReadInstallLoc(HKLM, NSIS_UNINST_KEY, 'InstallLocation', Found) or
     TryReadInstallLoc(HKCU, INNO_UNINST_KEY, 'InstallLocation', Found) or
     TryReadInstallLoc(HKCU, INNO_UNINST_KEY, 'Inno Setup: App Path', Found) or
     TryReadInstallLoc(HKCU, NSIS_UNINST_KEY, 'InstallLocation', Found) then
  begin
    PrevInstallDir := Found;
  end;
end;

function PickBestFreshInstallDir: string;
var
  SysDrive, Drives, Letter: string;
  I: Integer;
  Root, VolName, FsName: string;
  Serial, MaxComp, Flags: DWORD;
  FreeMB, TotalMB: Cardinal;
begin
  SysDrive := UpperCase(Copy(ExpandConstant('{sd}'), 1, 1));
  Drives := 'CDEFGHIJKLMNOPQRSTUVWXYZ';
  for I := 1 to Length(Drives) do
  begin
    Letter := Copy(Drives, I, 1);
    if Letter = SysDrive then
      Continue;
    Root := Letter + ':\';
    // Strictly require DRIVE_FIXED (skip optical CD-ROM, USB removable, network drives)
    if GetDriveTypeW(Root) <> DRIVE_FIXED then
      Continue;

    SetLength(VolName, 260);
    SetLength(FsName, 260);
    Serial := 0;
    MaxComp := 0;
    Flags := 0;
    if not GetVolumeInformationW(Root, VolName, 260, Serial, MaxComp, Flags, FsName, 260) then
      Continue;
    if (Flags and FILE_READ_ONLY_VOLUME) <> 0 then
      Continue;

    FreeMB := 0;
    TotalMB := 0;
    if GetSpaceOnDisk(Root, True, FreeMB, TotalMB) and (FreeMB >= MIN_FREE_MB) then
    begin
      Result := Letter + ':\Program Files\SnapArc';
      Exit;
    end;
  end;

  // Fallback to system C:\Program Files\SnapArc
  Result := ExpandConstant('{autopf}\SnapArc');
end;

function GetDefaultInstallDir(Param: string): string;
begin
  EnsurePrevInstallDetected;
  if PrevInstallDir <> '' then
    Result := PrevInstallDir
  else
    Result := PickBestFreshInstallDir;
end;

procedure CleanSnapArcFilesInDir(const Dir: string; CleanInnoUninstaller: Boolean);
begin
  if (Dir = '') or (not DirExists(Dir)) then
    Exit;
  // Remove only known SnapArc binaries & installer artifacts; never touch snaparc.toml or unrelated files
  DeleteFile(AddBackslash(Dir) + 'snaparc.exe');
  DeleteFile(AddBackslash(Dir) + 'LICENSE-MIT');
  DeleteFile(AddBackslash(Dir) + 'LICENSE-APACHE');
  DeleteFile(AddBackslash(Dir) + 'LICENSE-UNRAR');
  DeleteFile(AddBackslash(Dir) + 'Uninstall.exe');
  if CleanInnoUninstaller then
  begin
    DeleteFile(AddBackslash(Dir) + 'unins000.exe');
    DeleteFile(AddBackslash(Dir) + 'unins000.dat');
    DeleteFile(AddBackslash(Dir) + 'unins000.msg');
    DeleteFile(AddBackslash(Dir) + 'unins001.exe');
    DeleteFile(AddBackslash(Dir) + 'unins001.dat');
    DeleteFile(AddBackslash(Dir) + 'unins001.msg');
  end;
end;

procedure CurStepChanged(CurStep: TSetupStep);
var
  TargetDir, OldCfg, NewCfg, UserProg: string;
  ResultCode: Integer;
begin
  if CurStep = ssInstall then
  begin
    EnsurePrevInstallDetected;

    // 1. Terminate any running SnapArc instances cleanly before replacement
    Exec(ExpandConstant('{sys}\taskkill.exe'), '/F /IM snaparc.exe', '', SW_HIDE, ewWaitUntilTerminated, ResultCode);
    Sleep(300);

    TargetDir := RemoveBackslashUnlessRoot(ExpandConstant('{app}'));

    // 2. Clean previous installation before copying new files, preserving user settings
    //    (`%APPDATA%\SnapArc\config.toml` is never touched; any portable `snaparc.toml` is preserved/migrated)
    if PrevInstallDir <> '' then
    begin
      if CompareText(PrevInstallDir, TargetDir) <> 0 then
      begin
        if FileExists(AddBackslash(PrevInstallDir) + 'snaparc.exe') then
          Exec(AddBackslash(PrevInstallDir) + 'snaparc.exe', '--unregister-shell', '', SW_HIDE, ewWaitUntilTerminated, ResultCode);

        OldCfg := AddBackslash(PrevInstallDir) + 'snaparc.toml';
        NewCfg := AddBackslash(TargetDir) + 'snaparc.toml';
        if FileExists(OldCfg) then
        begin
          ForceDirectories(TargetDir);
          if not FileExists(NewCfg) then
            FileCopy(OldCfg, NewCfg, False);
          DeleteFile(OldCfg);
        end;

        CleanSnapArcFilesInDir(PrevInstallDir, True);
        // Safe remove: only deletes directory if completely empty
        RemoveDir(PrevInstallDir);
      end;
    end;

    // Clean existing binaries & legacy NSIS uninstaller in target directory before installing
    CleanSnapArcFilesInDir(TargetDir, False);

    // 3. Clean legacy per-user shortcuts and cross-installer uninstall entries to prevent duplicates
    UserProg := ExpandConstant('{userprograms}');
    DeleteFile(AddBackslash(UserProg) + 'SnapArc.lnk');
    DeleteFile(AddBackslash(UserProg) + 'SnapArc\SnapArc.lnk');
    DeleteFile(AddBackslash(UserProg) + 'SnapArc\卸载 SnapArc.lnk');
    RemoveDir(AddBackslash(UserProg) + 'SnapArc');

    RegDeleteKeyIncludingSubkeys(HKCU, NSIS_UNINST_KEY);
    RegDeleteKeyIncludingSubkeys(HKCU, INNO_UNINST_KEY);
    RegDeleteKeyIncludingSubkeys(HKLM, NSIS_UNINST_KEY);
  end;
end;
