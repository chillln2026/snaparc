; SnapArc Windows 10 (x64) NSIS Installer Script
; Builds natively on both Windows and Linux via `makensis` (NSIS 3.x)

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

!include "MUI2.nsh"
!include "x64.nsh"
!include "FileFunc.nsh"

Name "${APP_NAME} ${APP_VERSION}"
OutFile "${OUT_FILE}"
InstallDir "$LOCALAPPDATA\Programs\${APP_NAME}"
InstallDirRegKey HKCU "${UNINST_KEY}" "InstallLocation"
RequestExecutionLevel user
BrandingText "SnapArc ${APP_VERSION} — Minimalist Win10 Archiver"

!define MUI_ABORTWARNING
!define MUI_ICON "..\assets\icon\snaparc.ico"
!define MUI_UNICON "..\assets\icon\snaparc.ico"
!define MUI_FINISHPAGE_RUN "$INSTDIR\snaparc.exe"
!define MUI_FINISHPAGE_RUN_TEXT "立即启动 SnapArc (Launch SnapArc)"

!insertmacro MUI_PAGE_WELCOME
!insertmacro MUI_PAGE_LICENSE "..\LICENSE-MIT"
!insertmacro MUI_PAGE_COMPONENTS
!insertmacro MUI_PAGE_DIRECTORY
!insertmacro MUI_PAGE_INSTFILES
!insertmacro MUI_PAGE_FINISH

!insertmacro MUI_UNPAGE_CONFIRM
!insertmacro MUI_UNPAGE_INSTFILES

!insertmacro MUI_LANGUAGE "SimpChinese"
!insertmacro MUI_LANGUAGE "English"

Function .onInit
  ${IfNot} ${RunningX64}
    MessageBox MB_OK|MB_ICONSTOP "SnapArc 仅支持 64 位 Windows 10/11 (x64)。"
    Abort
  ${EndIf}
FunctionEnd

Section "SnapArc 主程序 (必需)" SecCore
  SectionIn RO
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

  WriteRegStr HKCU "${UNINST_KEY}" "DisplayName" "${APP_NAME} ${APP_VERSION}"
  WriteRegStr HKCU "${UNINST_KEY}" "DisplayVersion" "${APP_VERSION}"
  WriteRegStr HKCU "${UNINST_KEY}" "Publisher" "${APP_PUBLISHER}"
  WriteRegStr HKCU "${UNINST_KEY}" "URLInfoAbout" "${APP_URL}"
  WriteRegStr HKCU "${UNINST_KEY}" "InstallLocation" "$INSTDIR"
  WriteRegStr HKCU "${UNINST_KEY}" "DisplayIcon" "$INSTDIR\snaparc.exe,0"
  WriteRegStr HKCU "${UNINST_KEY}" "UninstallString" '"$INSTDIR\Uninstall.exe"'
  WriteRegStr HKCU "${UNINST_KEY}" "QuietUninstallString" '"$INSTDIR\Uninstall.exe" /S'
  WriteRegDWORD HKCU "${UNINST_KEY}" "EstimatedSize" "$0"
  WriteRegDWORD HKCU "${UNINST_KEY}" "NoModify" 1
  WriteRegDWORD HKCU "${UNINST_KEY}" "NoRepair" 1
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
  !insertmacro MUI_DESCRIPTION_TEXT ${SecCore} "安装 SnapArc 单文件主程序与开源协议文件（无需管理员权限）。"
  !insertmacro MUI_DESCRIPTION_TEXT ${SecContextMenu} "在 Windows 10 资源管理器一级右键菜单置顶「一键解压 (SnapArc)」，无需展开二级菜单。"
  !insertmacro MUI_DESCRIPTION_TEXT ${SecAssociations} "将常见压缩包格式关联至 SnapArc（可在软件设置中随时切换双击为预览或一键解压）。"
  !insertmacro MUI_DESCRIPTION_TEXT ${SecDesktop} "在桌面创建 SnapArc 快捷方式。"
!insertmacro MUI_FUNCTION_DESCRIPTION_END

Section "Uninstall"
  nsExec::ExecToLog '"$INSTDIR\snaparc.exe" --unregister-shell'

  Delete "$DESKTOP\${APP_NAME}.lnk"
  Delete "$SMPROGRAMS\${APP_NAME}\${APP_NAME}.lnk"
  Delete "$SMPROGRAMS\${APP_NAME}\卸载 ${APP_NAME}.lnk"
  RMDir "$SMPROGRAMS\${APP_NAME}"

  Delete "$INSTDIR\snaparc.exe"
  Delete "$INSTDIR\LICENSE-MIT"
  Delete "$INSTDIR\LICENSE-APACHE"
  Delete "$INSTDIR\LICENSE-UNRAR"
  Delete "$INSTDIR\Uninstall.exe"
  RMDir "$INSTDIR"

  DeleteRegKey HKCU "${UNINST_KEY}"
SectionEnd
