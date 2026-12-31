; SnapArc Windows 10/11 (x64) NSIS Installer Script
; Builds natively on both Windows and Linux via `makensis` (NSIS 3.x)
;
; Default install location strategy:
;   1. Upgrade/reinstall: reads previous InstallLocation from registry (HKLM / legacy HKCU, NSIS / Inno).
;   2. Fresh install: prefers first writable non-system fixed local drive (`D:\Program Files\SnapArc`, ...),
;      falling back to `C:\Program Files\SnapArc` (`$PROGRAMFILES64\SnapArc`).
; Upgrade cleanup strategy:
;   Closes running SnapArc, cleans old installation binaries/shortcuts/stale uninstall keys before installing,
;   while strictly preserving user settings (`%APPDATA%\SnapArc\config.toml` and any portable `snaparc.toml`).

!ifdef TARGET_AMD64
  Target amd64-unicode
!endif
Unicode True
SetCompressor /SOLID lzma
SetCompressorDictSize 32

!ifndef APP_VERSION
  !define APP_VERSION "0.1.0"
!endif

!ifndef SOURCE_EXE
  !define SOURCE_EXE "..\target\x86_64-pc-windows-msvc\release\snaparc.exe"
!endif

!ifndef OUT_FILE
  !define OUT_FILE "..\dist\SnapArc-v${APP_VERSION}-win64-setup.exe"
!endif

!define APP_NAME "SnapArc"
!define APP_PUBLISHER "chillln2026"
!define APP_URL "https://github.com/chillln2026/snaparc"
!define UNINST_KEY "Software\Microsoft\Windows\CurrentVersion\Uninstall\SnapArc"
!define INNO_UNINST_KEY "Software\Microsoft\Windows\CurrentVersion\Uninstall\{9E5A3D61-4C2B-4B9E-8F14-3B2E94A7D6C2}_is1"

!include "MUI2.nsh"
!include "x64.nsh"
!include "FileFunc.nsh"
!include "LogicLib.nsh"

Name "${APP_NAME} ${APP_VERSION}"
OutFile "${OUT_FILE}"
InstallDir "$PROGRAMFILES64\${APP_NAME}"
RequestExecutionLevel admin
BrandingText "SnapArc ${APP_VERSION} — 轻量极速 Win10/11 解压缩工具"

Var PrevInstallDir

!define MUI_ABORTWARNING
!define MUI_ICON "..\assets\icon\snaparc.ico"
!define MUI_UNICON "..\assets\icon\snaparc.ico"
!define MUI_FINISHPAGE_RUN
!define MUI_FINISHPAGE_RUN_FUNCTION "LaunchSnapArc"
!define MUI_FINISHPAGE_RUN_TEXT "立即启动 SnapArc"

!insertmacro MUI_PAGE_WELCOME
!insertmacro MUI_PAGE_LICENSE "..\LICENSE-MIT"
!insertmacro MUI_PAGE_COMPONENTS
!insertmacro MUI_PAGE_DIRECTORY
!insertmacro MUI_PAGE_INSTFILES
!insertmacro MUI_PAGE_FINISH

!insertmacro MUI_UNPAGE_CONFIRM
!insertmacro MUI_UNPAGE_INSTFILES

!insertmacro MUI_LANGUAGE "SimpChinese"

; Normalize a registry path: strip surrounding quotes and trailing backslash (unless drive root).
; Input/Output: $0
Function NormalizeDirPath
  Push $1
  Push $2

  ${If} $0 == ""
    Goto done
  ${EndIf}

  ; Strip leading quote
  StrCpy $1 $0 1
  ${If} $1 == '"'
    StrCpy $0 $0 "" 1
  ${EndIf}

  ; Strip trailing quote
  StrCpy $1 $0 1 -1
  ${If} $1 == '"'
    StrCpy $0 $0 -1
  ${EndIf}

  ; Strip trailing backslash unless drive root like "C:\"
  loop_slash:
    StrLen $2 $0
    ${If} $2 <= 3
      Goto done
    ${EndIf}
    StrCpy $1 $0 1 -1
    ${If} $1 == '\'
      StrCpy $0 $0 -1
      Goto loop_slash
    ${EndIf}

  done:
  Pop $2
  Pop $1
FunctionEnd

; Validate that the drive root of path in $0 is currently mounted and not an optical drive.
; Input: $0 (path) -> Output: $1 (1 = valid, 0 = invalid)
Function IsDriveRootAvailable
  Push $2
  Push $3
  StrCpy $1 0

  StrLen $2 $0
  ${If} $2 < 3
    Goto done
  ${EndIf}

  StrCpy $2 $0 3
  System::Call 'kernel32::GetDriveType(t r2) i .r3'
  ; Accept DRIVE_FIXED (3), DRIVE_REMOVABLE (2), DRIVE_REMOTE (4), DRIVE_RAMDISK (6)
  ; Reject DRIVE_UNKNOWN (0), DRIVE_NO_ROOT_DIR (1), DRIVE_CDROM (5)
  ${If} $3 == 3
  ${OrIf} $3 == 2
  ${OrIf} $3 == 4
  ${OrIf} $3 == 6
    StrCpy $1 1
  ${EndIf}

  done:
  Pop $3
  Pop $2
FunctionEnd

; Check previous SnapArc installation across HKLM/HKCU (NSIS & Inno Setup keys).
; Sets $PrevInstallDir if found on an available drive.
Function DetectPreviousInstall
  Push $0
  Push $1
  StrCpy $PrevInstallDir ""

  ; 1. HKLM NSIS Uninstall key
  ReadRegStr $0 HKLM "${UNINST_KEY}" "InstallLocation"
  Call NormalizeDirPath
  Call IsDriveRootAvailable
  ${If} $1 == 1
    StrCpy $PrevInstallDir $0
    Goto found
  ${EndIf}

  ; 2. HKLM Inno Setup Uninstall key
  ReadRegStr $0 HKLM "${INNO_UNINST_KEY}" "InstallLocation"
  Call NormalizeDirPath
  Call IsDriveRootAvailable
  ${If} $1 == 1
    StrCpy $PrevInstallDir $0
    Goto found
  ${EndIf}

  ReadRegStr $0 HKLM "${INNO_UNINST_KEY}" "Inno Setup: App Path"
  Call NormalizeDirPath
  Call IsDriveRootAvailable
  ${If} $1 == 1
    StrCpy $PrevInstallDir $0
    Goto found
  ${EndIf}

  ; 3. Legacy HKCU NSIS Uninstall key
  ReadRegStr $0 HKCU "${UNINST_KEY}" "InstallLocation"
  Call NormalizeDirPath
  Call IsDriveRootAvailable
  ${If} $1 == 1
    StrCpy $PrevInstallDir $0
    Goto found
  ${EndIf}

  ; 4. Legacy HKCU Inno Setup Uninstall key
  ReadRegStr $0 HKCU "${INNO_UNINST_KEY}" "InstallLocation"
  Call NormalizeDirPath
  Call IsDriveRootAvailable
  ${If} $1 == 1
    StrCpy $PrevInstallDir $0
    Goto found
  ${EndIf}

  ReadRegStr $0 HKCU "${INNO_UNINST_KEY}" "Inno Setup: App Path"
  Call NormalizeDirPath
  Call IsDriveRootAvailable
  ${If} $1 == 1
    StrCpy $PrevInstallDir $0
    Goto found
  ${EndIf}

  found:
  Pop $1
  Pop $0
FunctionEnd

; Pick default install directory for fresh installation:
;   Prefer first writable non-system fixed local drive (`D:\Program Files\SnapArc`, ... >= 200 MB free),
;   fallback to `C:\Program Files\SnapArc` (`$PROGRAMFILES64\SnapArc`).
; Output: $0
Function PickBestFreshInstallDir
  Push $1
  Push $2
  Push $3
  Push $4
  Push $5
  Push $6

  ReadEnvStr $1 "SystemDrive"
  StrCpy $1 $1 1
  StrCpy $2 "CDEFGHIJKLMNOPQRSTUVWXYZ"
  StrCpy $3 0

  scan_loop:
    StrCpy $4 $2 1 $3
    ${If} $4 == ""
      Goto fallback
    ${EndIf}

    ; Skip system drive (normally C:)
    ${If} $4 != $1
      StrCpy $5 "$4:\"
      ; Must be DRIVE_FIXED (3) — strictly skips CD-ROM (5), removable USB (2), network (4)
      System::Call 'kernel32::GetDriveType(t r5) i .r6'
      ${If} $6 == 3
        ; Verify mounted & writable (FILE_READ_ONLY_VOLUME = 0x00080000 not set)
        System::Call 'kernel32::GetVolumeInformation(t r5, p 0, i 0, p 0, p 0, *i .r6, p 0, i 0) i .r0'
        ${If} $0 != 0
          IntOp $6 $6 & 0x00080000
          ${If} $6 == 0
            ; Require at least 200 MB free to skip tiny OEM/recovery partitions
            ClearErrors
            ${DriveSpace} "$5" "/D=F /S=M" $6
            ${IfNot} ${Errors}
              ${If} $6 >= 200
                StrCpy $0 "$4:\Program Files\${APP_NAME}"
                Goto done
              ${EndIf}
            ${EndIf}
          ${EndIf}
        ${EndIf}
      ${EndIf}
    ${EndIf}

    IntOp $3 $3 + 1
    Goto scan_loop

  fallback:
    StrCpy $0 "$PROGRAMFILES64\${APP_NAME}"

  done:
  Pop $6
  Pop $5
  Pop $4
  Pop $3
  Pop $2
  Pop $1
FunctionEnd

; Clean known SnapArc binaries & installer artifacts in directory passed via $0.
; NEVER deletes portable `snaparc.toml` or unrelated files in shared directories.
Function CleanSnapArcFilesInDir
  ${If} $0 == ""
    Return
  ${EndIf}
  ${If} ${FileExists} "$0\*.*"
    Delete "$0\snaparc.exe"
    Delete "$0\LICENSE-MIT"
    Delete "$0\LICENSE-APACHE"
    Delete "$0\LICENSE-UNRAR"
    Delete "$0\Uninstall.exe"
    Delete "$0\unins000.exe"
    Delete "$0\unins000.dat"
    Delete "$0\unins000.msg"
    Delete "$0\unins001.exe"
    Delete "$0\unins001.dat"
    Delete "$0\unins001.msg"
  ${EndIf}
FunctionEnd

; Launch SnapArc at normal user integrity via explorer.exe so Windows Explorer drag-and-drop works.
Function LaunchSnapArc
  Exec '"$WINDIR\explorer.exe" "$INSTDIR\snaparc.exe"'
FunctionEnd

Function .onInit
  ${IfNot} ${RunningX64}
    MessageBox MB_OK|MB_ICONSTOP "SnapArc 仅支持 64 位 Windows 10/11 (x64)。"
    Abort
  ${EndIf}

  InitPluginsDir
  SetRegView 64
  SetShellVarContext all

  Call DetectPreviousInstall

  ; Only override $INSTDIR if the user did not specify an explicit `/D=...` CLI argument
  ${If} $INSTDIR == "$PROGRAMFILES64\${APP_NAME}"
    ${If} $PrevInstallDir != ""
      StrCpy $INSTDIR $PrevInstallDir
    ${Else}
      Call PickBestFreshInstallDir
      StrCpy $INSTDIR $0
    ${EndIf}
  ${EndIf}
FunctionEnd

Function un.onInit
  InitPluginsDir
  SetRegView 64
  SetShellVarContext all
FunctionEnd

Section "SnapArc 主程序 (必需)" SecCore
  SectionIn RO

  ; 1. Stop any running SnapArc instances before cleanup/replacement
  DetailPrint "正在关闭运行中的 SnapArc 进程..."
  nsExec::ExecToLog '"$SYSDIR\taskkill.exe" /F /IM snaparc.exe'
  Sleep 300

  ; 2. Clean previous installation BEFORE installing new files, strictly preserving user settings
  ;    (`%APPDATA%\SnapArc\config.toml` is never touched; any portable `snaparc.toml` is preserved/migrated)
  StrCpy $0 $INSTDIR
  Call NormalizeDirPath
  StrCpy $INSTDIR $0

  ${If} $PrevInstallDir != ""
    DetailPrint "检测到旧版本（$PrevInstallDir），正在先清理旧程序并保留配置..."
    ${If} $PrevInstallDir != $INSTDIR
      ; Unregister shell entries pointing to the old executable path before removing it
      ${If} ${FileExists} "$PrevInstallDir\snaparc.exe"
        nsExec::ExecToLog '"$PrevInstallDir\snaparc.exe" --unregister-shell'
      ${EndIf}

      ; Migrate portable snaparc.toml if present in old folder
      ${If} ${FileExists} "$PrevInstallDir\snaparc.toml"
        CreateDirectory "$INSTDIR"
        ${IfNot} ${FileExists} "$INSTDIR\snaparc.toml"
          CopyFiles /SILENT "$PrevInstallDir\snaparc.toml" "$INSTDIR\snaparc.toml"
        ${EndIf}
        Delete "$PrevInstallDir\snaparc.toml"
      ${EndIf}

      StrCpy $0 $PrevInstallDir
      Call CleanSnapArcFilesInDir
      ; Remove old folder only if completely empty
      RMDir "$PrevInstallDir"
    ${EndIf}
  ${EndIf}

  ; Also clean stale binaries/uninstallers inside target directory before writing new files
  StrCpy $0 $INSTDIR
  Call CleanSnapArcFilesInDir

  ; Clean legacy per-user shortcuts and stale Uninstall entries to avoid duplicates
  SetShellVarContext current
  Delete "$SMPROGRAMS\${APP_NAME}\${APP_NAME}.lnk"
  Delete "$SMPROGRAMS\${APP_NAME}\卸载 ${APP_NAME}.lnk"
  Delete "$SMPROGRAMS\${APP_NAME}.lnk"
  RMDir "$SMPROGRAMS\${APP_NAME}"
  SetShellVarContext all

  DeleteRegKey HKCU "${UNINST_KEY}"
  DeleteRegKey HKCU "${INNO_UNINST_KEY}"
  DeleteRegKey HKLM "${INNO_UNINST_KEY}"

  ; 3. Freshly install SnapArc single-file binary & license files
  SetOutPath "$INSTDIR"
  File "/oname=snaparc.exe" "${SOURCE_EXE}"
  File "..\LICENSE-MIT"
  File "..\LICENSE-APACHE"
  File "..\LICENSE-UNRAR"

  WriteUninstaller "$INSTDIR\Uninstall.exe"

  CreateDirectory "$SMPROGRAMS\${APP_NAME}"
  CreateShortCut "$SMPROGRAMS\${APP_NAME}\${APP_NAME}.lnk" "$INSTDIR\snaparc.exe"
  CreateShortCut "$SMPROGRAMS\${APP_NAME}\卸载 ${APP_NAME}.lnk" "$INSTDIR\Uninstall.exe"

  ${GetSize} "$INSTDIR" "/S=0K" $0 $1 $2
  IntFmt $0 "0x%08X" $0

  WriteRegStr HKLM "${UNINST_KEY}" "DisplayName" "${APP_NAME} ${APP_VERSION}"
  WriteRegStr HKLM "${UNINST_KEY}" "DisplayVersion" "${APP_VERSION}"
  WriteRegStr HKLM "${UNINST_KEY}" "Publisher" "${APP_PUBLISHER}"
  WriteRegStr HKLM "${UNINST_KEY}" "URLInfoAbout" "${APP_URL}"
  WriteRegStr HKLM "${UNINST_KEY}" "InstallLocation" "$INSTDIR"
  WriteRegStr HKLM "${UNINST_KEY}" "DisplayIcon" "$INSTDIR\snaparc.exe,0"
  WriteRegStr HKLM "${UNINST_KEY}" "UninstallString" '"$INSTDIR\Uninstall.exe"'
  WriteRegStr HKLM "${UNINST_KEY}" "QuietUninstallString" '"$INSTDIR\Uninstall.exe" /S'
  WriteRegDWORD HKLM "${UNINST_KEY}" "EstimatedSize" "$0"
  WriteRegDWORD HKLM "${UNINST_KEY}" "NoModify" 1
  WriteRegDWORD HKLM "${UNINST_KEY}" "NoRepair" 1
SectionEnd

Section "注册 Win10 一级置顶「一键解压」右键菜单 (推荐)" SecContextMenu
  nsExec::ExecToLog '"$INSTDIR\snaparc.exe" --register-context-menu'
SectionEnd

Section "关联常见压缩包格式 (.zip / .7z / .rar / .tar / .gz / .zst)" SecAssociations
  nsExec::ExecToLog '"$INSTDIR\snaparc.exe" --register-assoc'
SectionEnd

Section /o "创建桌面快捷方式" SecDesktop
  CreateShortCut "$DESKTOP\${APP_NAME}.lnk" "$INSTDIR\snaparc.exe"
SectionEnd

!insertmacro MUI_FUNCTION_DESCRIPTION_BEGIN
  !insertmacro MUI_DESCRIPTION_TEXT ${SecCore} "安装 SnapArc 单文件主程序与开源协议文件（优先其他非系统盘 Program Files\SnapArc，C 盘兜底；更新时先清理旧程序并自动保留用户设置）。"
  !insertmacro MUI_DESCRIPTION_TEXT ${SecContextMenu} "在 Windows 10 资源管理器一级右键菜单置顶「一键解压 (SnapArc)」，无需展开二级菜单。"
  !insertmacro MUI_DESCRIPTION_TEXT ${SecAssociations} "将常见压缩包格式关联至 SnapArc（可在软件设置中随时切换双击为预览或一键解压）。"
  !insertmacro MUI_DESCRIPTION_TEXT ${SecDesktop} "在桌面创建 SnapArc 快捷方式。"
!insertmacro MUI_FUNCTION_DESCRIPTION_END

Section "Uninstall"
  nsExec::ExecToLog '"$SYSDIR\taskkill.exe" /F /IM snaparc.exe'
  Sleep 300

  nsExec::ExecToLog '"$INSTDIR\snaparc.exe" --unregister-shell'

  ; Remove All-Users shortcuts
  Delete "$DESKTOP\${APP_NAME}.lnk"
  Delete "$SMPROGRAMS\${APP_NAME}\${APP_NAME}.lnk"
  Delete "$SMPROGRAMS\${APP_NAME}\卸载 ${APP_NAME}.lnk"
  RMDir "$SMPROGRAMS\${APP_NAME}"

  ; Clean any legacy Current-User shortcuts
  SetShellVarContext current
  Delete "$DESKTOP\${APP_NAME}.lnk"
  Delete "$SMPROGRAMS\${APP_NAME}\${APP_NAME}.lnk"
  Delete "$SMPROGRAMS\${APP_NAME}\卸载 ${APP_NAME}.lnk"
  Delete "$SMPROGRAMS\${APP_NAME}.lnk"
  RMDir "$SMPROGRAMS\${APP_NAME}"
  SetShellVarContext all

  ; Remove installed binaries while preserving `%APPDATA%\SnapArc\config.toml`
  Delete "$INSTDIR\snaparc.exe"
  Delete "$INSTDIR\LICENSE-MIT"
  Delete "$INSTDIR\LICENSE-APACHE"
  Delete "$INSTDIR\LICENSE-UNRAR"
  Delete "$INSTDIR\Uninstall.exe"
  RMDir "$INSTDIR"

  DeleteRegKey HKLM "${UNINST_KEY}"
  DeleteRegKey HKCU "${UNINST_KEY}"
SectionEnd
