; CODM PC installer. Built by build.sh: makensis -DVERSION= -DSTAGE= -DOUTFILE=
Unicode true
!include "MUI2.nsh"
!include "FileFunc.nsh"

!define APPNAME "CODM PC"
!define UNINST_KEY "Software\Microsoft\Windows\CurrentVersion\Uninstall\CODM PC"

Name "${APPNAME} ${VERSION}"
OutFile "${OUTFILE}"
InstallDir "$LOCALAPPDATA\Programs\CODM PC"
RequestExecutionLevel user
SetCompressor /SOLID lzma
BrandingText "CODM PC ${VERSION}"

!define MUI_ICON "${STAGE}\app\icon.ico"
!define MUI_UNICON "${STAGE}\app\icon.ico"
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

  ; replace the program files (your settings and buttons live in %APPDATA%\CODM PC)
  RMDir /r "$INSTDIR\app"
  RMDir /r "$INSTDIR\python"
  SetOutPath "$INSTDIR"
  File /r "${STAGE}\*"

  SetOutPath "$INSTDIR\app"
  CreateShortcut "$SMPROGRAMS\CODM PC.lnk" "$INSTDIR\python\pythonw.exe" '"$INSTDIR\app\codmpc.py"' "$INSTDIR\app\icon.ico"
  CreateShortcut "$DESKTOP\CODM PC.lnk" "$INSTDIR\python\pythonw.exe" '"$INSTDIR\app\codmpc.py"' "$INSTDIR\app\icon.ico"

  WriteUninstaller "$INSTDIR\uninstall.exe"
  WriteRegStr HKCU "${UNINST_KEY}" "DisplayName" "${APPNAME}"
  WriteRegStr HKCU "${UNINST_KEY}" "DisplayVersion" "${VERSION}"
  WriteRegStr HKCU "${UNINST_KEY}" "DisplayIcon" "$INSTDIR\app\icon.ico"
  WriteRegStr HKCU "${UNINST_KEY}" "Publisher" "CODM PC"
  WriteRegStr HKCU "${UNINST_KEY}" "UninstallString" '"$INSTDIR\uninstall.exe"'
  WriteRegDWORD HKCU "${UNINST_KEY}" "NoModify" 1
  WriteRegDWORD HKCU "${UNINST_KEY}" "NoRepair" 1

  ; after a one-click update (/S /UPDATE), reopen the app
  ${GetParameters} $0
  ClearErrors
  ${GetOptions} $0 "/UPDATE" $1
  IfErrors +3
    SetOutPath "$INSTDIR\app"
    Exec '"$INSTDIR\python\pythonw.exe" "$INSTDIR\app\codmpc.py"'
SectionEnd

Function LaunchApp
  SetOutPath "$INSTDIR\app"
  Exec '"$INSTDIR\python\pythonw.exe" "$INSTDIR\app\codmpc.py"'
FunctionEnd

Section "Uninstall"
  Delete "$SMPROGRAMS\CODM PC.lnk"
  Delete "$DESKTOP\CODM PC.lnk"
  RMDir /r "$INSTDIR"
  DeleteRegKey HKCU "${UNINST_KEY}"
SectionEnd
