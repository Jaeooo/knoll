; Builds target\Knoll-Setup.exe with NSIS 3: makensis windows/knoll.nsi (after cargo build --release)
; Installs for the current user only, so Windows does not ask for administrator rights.
Unicode true
ManifestDPIAware true
SetCompressor /SOLID lzma
!include MUI2.nsh
!include FileFunc.nsh
!cd ".." ; makensis starts in the folder of this script
!searchparse /file Cargo.toml 'version = "' VERSION '"'
!define KEY "Software\Microsoft\Windows\CurrentVersion\Uninstall\Knoll"

Name "Knoll"
OutFile "target\Knoll-Setup.exe"
RequestExecutionLevel user
InstallDir "$LOCALAPPDATA\Programs\Knoll"
VIProductVersion "${VERSION}.0"
VIAddVersionKey ProductName "Knoll"
VIAddVersionKey FileDescription "Knoll Setup"
VIAddVersionKey FileVersion "${VERSION}"
VIAddVersionKey LegalCopyright "MIT License"

!define MUI_ICON "assets\icon.ico"
!define MUI_UNICON "assets\icon.ico"
!define MUI_FINISHPAGE_RUN "$INSTDIR\knoll.exe"
!insertmacro MUI_PAGE_INSTFILES
!insertmacro MUI_PAGE_FINISH
!insertmacro MUI_UNPAGE_CONFIRM
!insertmacro MUI_UNPAGE_INSTFILES
!insertmacro MUI_LANGUAGE "English"
!insertmacro MUI_LANGUAGE "Korean"
LangString OPEN ${LANG_ENGLISH} "Knoll is open. Close its window and try again."
LangString OPEN ${LANG_KOREAN} "Knoll이 열려 있습니다. 창을 닫고 다시 시도해 주세요."
LangString LEFT ${LANG_ENGLISH} "Performance collection could not be turned off. If you ignore this, the collector stays on this PC."
LangString LEFT ${LANG_KOREAN} "성능 수집을 끄지 못했습니다. 무시하면 수집기가 이 PC에 남습니다."

; Windows locks a running executable, so it cannot be opened for writing.
!macro WaitForClose
  ${Do}
    ${IfNot} ${FileExists} "$INSTDIR\knoll.exe"
      ${Break}
    ${EndIf}
    ClearErrors
    FileOpen $0 "$INSTDIR\knoll.exe" a
    ${IfNot} ${Errors}
      FileClose $0
      ${Break}
    ${EndIf}
    ${If} ${Cmd} `MessageBox MB_RETRYCANCEL|MB_ICONEXCLAMATION "$(OPEN)" /SD IDCANCEL IDCANCEL`
      SetErrorLevel 2
      Quit
    ${EndIf}
  ${Loop}
!macroend

Section
  !insertmacro WaitForClose
  SetOutPath "$INSTDIR"
  File "target\release\knoll.exe"
  WriteUninstaller "$INSTDIR\uninstall.exe"
  CreateShortcut "$SMPROGRAMS\Knoll.lnk" "$INSTDIR\knoll.exe"
  WriteRegStr HKCU "${KEY}" DisplayName "Knoll"
  WriteRegStr HKCU "${KEY}" DisplayVersion "${VERSION}"
  WriteRegStr HKCU "${KEY}" DisplayIcon "$INSTDIR\knoll.exe"
  WriteRegStr HKCU "${KEY}" Publisher "Jaeooo"
  WriteRegStr HKCU "${KEY}" InstallLocation "$INSTDIR"
  WriteRegStr HKCU "${KEY}" UninstallString '"$INSTDIR\uninstall.exe"'
  WriteRegStr HKCU "${KEY}" QuietUninstallString '"$INSTDIR\uninstall.exe" /S'
  ${GetTime} "" "L" $0 $1 $2 $3 $4 $5 $6
  WriteRegStr HKCU "${KEY}" InstallDate "$2$1$0"
  ${GetSize} "$INSTDIR" "/S=0K" $0 $1 $2
  WriteRegDWORD HKCU "${KEY}" EstimatedSize $0
  WriteRegDWORD HKCU "${KEY}" NoModify 1
  WriteRegDWORD HKCU "${KEY}" NoRepair 1
SectionEnd

; The history in %LOCALAPPDATA%\Knoll stays.
Section Uninstall
  !insertmacro WaitForClose
  retry:
  ClearErrors
  ExecWait '"$INSTDIR\knoll.exe" --uninstall' $0
  ${If} ${Errors}
  ${OrIf} $0 <> 0
    MessageBox MB_ABORTRETRYIGNORE|MB_ICONEXCLAMATION "$(LEFT)" /SD IDABORT IDRETRY retry IDIGNORE remove
    SetErrorLevel 2
    Quit
  ${EndIf}
  remove:
  ; Leaves the folder, which would otherwise stay locked.
  SetOutPath "$TEMP"
  Delete "$INSTDIR\knoll.exe"
  Delete "$INSTDIR\uninstall.exe"
  RMDir "$INSTDIR"
  Delete "$SMPROGRAMS\Knoll.lnk"
  DeleteRegKey HKCU "${KEY}"
SectionEnd
