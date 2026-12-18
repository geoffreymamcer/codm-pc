; CODM PC installer. Built by the release workflow:
;   makensis -DVERSION= -DSTAGE= -DOUTFILE= installer/codm-pc.nsi
; STAGE holds the portable app: CODM PC.exe, FFmpeg DLLs, bin\ (adb, scrcpy server), keymaps\.
; Also updates the Python versions (v1.x) in place: same folder, same uninstall entry.
Unicode true
!include "MUI2.nsh"
!include "FileFunc.nsh"

!define APPNAME "CODM PC"
!define UNINST_KEY "Software\Microsoft\Windows\CurrentVersion\Uninstall\CODM PC"
!define EXE "CODM PC.exe"

Name "${APPNAME} ${VERSION}"
OutFile "${OUTFILE}"
InstallDir "$LOCALAPPDATA\Programs\CODM PC"
RequestExecutionLevel user
SetCompressor /SOLID lzma
BrandingText "CODM PC ${VERSION}"

!define MUI_ICON "${STAGE}\icon.ico"
!define MUI_UNICON "${STAGE}\icon.ico"
!define MUI_FINISHPAGE_RUN
!define MUI_FINISHPAGE_RUN_FUNCTION LaunchApp
!define MUI_FINISHPAGE_RUN_TEXT "Open CODM PC now"

!insertmacro MUI_PAGE_DIRECTORY
!insertmacro MUI_PAGE_INSTFILES
!insertmacro MUI_PAGE_FINISH
!insertmacro MUI_UNPAGE_CONFIRM
!insertmacro MUI_UNPAGE_INSTFILES
!insertmacro MUI_LANGUAGE "English"

Section "Install"
  ; an update starts us right before the app closes: give it a moment
  IfSilent 0 +2
    Sleep 2500

  ; adb keeps a background server running from the install folder: stop it
  ; so its files can be replaced (old Python layout and new layout)
  IfFileExists "$INSTDIR\app\bin\platform-tools\adb.exe" 0 +2
    nsExec::Exec '"$INSTDIR\app\bin\platform-tools\adb.exe" kill-server'
  IfFileExists "$INSTDIR\bin\platform-tools\adb.exe" 0 +2
    nsExec::Exec '"$INSTDIR\bin\platform-tools\adb.exe" kill-server'

  ; replace the program files (your settings and buttons live in %APPDATA%\CODM PC)
  RMDir /r "$INSTDIR\app"
  RMDir /r "$INSTDIR\python"
  RMDir /r "$INSTDIR\bin"
  RMDir /r "$INSTDIR\keymaps"
  Delete "$INSTDIR\*.dll"
  SetOutPath "$INSTDIR"
  File /r "${STAGE}\*"

  CreateShortcut "$SMPROGRAMS\CODM PC.lnk" "$INSTDIR\${EXE}" "" "$INSTDIR\icon.ico"
  CreateShortcut "$DESKTOP\CODM PC.lnk" "$INSTDIR\${EXE}" "" "$INSTDIR\icon.ico"

  WriteUninstaller "$INSTDIR\uninstall.exe"
  WriteRegStr HKCU "${UNINST_KEY}" "DisplayName" "${APPNAME}"
  WriteRegStr HKCU "${UNINST_KEY}" "DisplayVersion" "${VERSION}"
  WriteRegStr HKCU "${UNINST_KEY}" "DisplayIcon" "$INSTDIR\icon.ico"
  WriteRegStr HKCU "${UNINST_KEY}" "Publisher" "CODM PC"
  WriteRegStr HKCU "${UNINST_KEY}" "UninstallString" '"$INSTDIR\uninstall.exe"'
  WriteRegDWORD HKCU "${UNINST_KEY}" "NoModify" 1
  WriteRegDWORD HKCU "${UNINST_KEY}" "NoRepair" 1

  ; after a one-click update (/S /UPDATE), reopen the app
  ${GetParameters} $0
  ClearErrors
  ${GetOptions} $0 "/UPDATE" $1
  IfErrors +3
    SetOutPath "$INSTDIR"
    Exec '"$INSTDIR\${EXE}"'
SectionEnd

Function LaunchApp
  SetOutPath "$INSTDIR"
  Exec '"$INSTDIR\${EXE}"'
FunctionEnd

Section "Uninstall"
  IfFileExists "$INSTDIR\bin\platform-tools\adb.exe" 0 +2
    nsExec::Exec '"$INSTDIR\bin\platform-tools\adb.exe" kill-server'
  Delete "$SMPROGRAMS\CODM PC.lnk"
  Delete "$DESKTOP\CODM PC.lnk"
  RMDir /r "$INSTDIR"
  DeleteRegKey HKCU "${UNINST_KEY}"
SectionEnd
