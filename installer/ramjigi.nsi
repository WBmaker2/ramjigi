; 램지기 설치 프로그램 (사용자별 설치, 관리자 권한 불필요)
Unicode true
Target amd64-unicode
!include MUI2.nsh
!include x64.nsh
!include WinVer.nsh
!include Sections.nsh
!include LogicLib.nsh
!include FileFunc.nsh

!define VERSION "1.2.0"
!define UNINST "Software\Microsoft\Windows\CurrentVersion\Uninstall\RamJigi"
!define RUN "Software\Microsoft\Windows\CurrentVersion\Run"

Name "램지기"
OutFile "..\dist\RamJigi-Setup-${VERSION}.exe"
InstallDir "$LOCALAPPDATA\Programs\RamJigi"
RequestExecutionLevel user
SetCompressor /SOLID lzma
ManifestDPIAware true

!define MUI_ICON "..\assets\app.ico"
!define MUI_UNICON "..\assets\app.ico"
!define MUI_COMPONENTSPAGE_NODESC
!define MUI_FINISHPAGE_RUN "$INSTDIR\RamJigi.exe"
!define MUI_FINISHPAGE_RUN_TEXT "램지기 실행"

!insertmacro MUI_PAGE_COMPONENTS
!insertmacro MUI_PAGE_INSTFILES
!insertmacro MUI_PAGE_FINISH
!insertmacro MUI_UNPAGE_CONFIRM
!insertmacro MUI_UNPAGE_INSTFILES
!insertmacro MUI_LANGUAGE "Korean"

VIProductVersion "${VERSION}.0"
VIAddVersionKey /LANG=${LANG_KOREAN} "ProductName" "램지기"
VIAddVersionKey /LANG=${LANG_KOREAN} "FileDescription" "램지기 설치 프로그램"
VIAddVersionKey /LANG=${LANG_KOREAN} "FileVersion" "${VERSION}"
VIAddVersionKey /LANG=${LANG_KOREAN} "ProductVersion" "${VERSION}"
VIAddVersionKey /LANG=${LANG_KOREAN} "LegalCopyright" ""


Section "램지기 (필수)" SEC_MAIN
  SectionIn RO
  SetOutPath "$INSTDIR"
  ; 업데이트 설치라면 실행 중인 램지기를 먼저 정상 종료합니다.
  IfFileExists "$INSTDIR\RamJigi.exe" 0 +2
    ExecWait '"$INSTDIR\RamJigi.exe" --quit'
  ; 업데이트를 확인하던 프로세스까지 완전히 끝날 때까지 최대 10초 기다립니다.
  ${For} $1 1 40
    ClearErrors
    Delete "$INSTDIR\RamJigi.exe"
    ${IfNot} ${FileExists} "$INSTDIR\RamJigi.exe"
      ${Break}
    ${EndIf}
    Sleep 250
  ${Next}
  ${If} ${FileExists} "$INSTDIR\RamJigi.exe"
    MessageBox MB_ICONSTOP "램지기가 아직 실행 중이라 설치하지 못했습니다. 램지기를 종료하고 다시 시도해 주세요."
    Abort
  ${EndIf}
  File "..\target\x86_64-pc-windows-gnu\release\RamJigi.exe"
  WriteUninstaller "$INSTDIR\Uninstall.exe"
  CreateShortcut "$SMPROGRAMS\램지기.lnk" "$INSTDIR\RamJigi.exe"

  WriteRegStr HKCU "${UNINST}" "DisplayName" "램지기"
  WriteRegStr HKCU "${UNINST}" "DisplayVersion" "${VERSION}"
  WriteRegStr HKCU "${UNINST}" "DisplayIcon" "$INSTDIR\RamJigi.exe"
  WriteRegStr HKCU "${UNINST}" "Publisher" "WBmaker"
  WriteRegStr HKCU "${UNINST}" "InstallLocation" "$INSTDIR"
  WriteRegStr HKCU "${UNINST}" "UninstallString" '"$INSTDIR\Uninstall.exe"'
  WriteRegStr HKCU "${UNINST}" "QuietUninstallString" '"$INSTDIR\Uninstall.exe" /S'
  WriteRegDWORD HKCU "${UNINST}" "EstimatedSize" 400
  WriteRegDWORD HKCU "${UNINST}" "NoModify" 1
  WriteRegDWORD HKCU "${UNINST}" "NoRepair" 1
SectionEnd

Section "윈도우 시작 시 자동 실행" SEC_AUTO
  WriteRegStr HKCU "${RUN}" "RamJigi" '"$INSTDIR\RamJigi.exe" --tray'
SectionEnd

Section "바탕 화면 바로 가기" SEC_DESKTOP
  CreateShortcut "$DESKTOP\램지기.lnk" "$INSTDIR\RamJigi.exe"
SectionEnd

; 앱에서 업데이트한 경우에는 설치 화면 없이 끝나므로 직접 다시 실행합니다.
Function .onInstSuccess
  ${GetParameters} $0
  ClearErrors
  ${GetOptions} $0 "/RELAUNCH" $1
  ${IfNot} ${Errors}
    Exec '"$INSTDIR\RamJigi.exe"'
  ${EndIf}
FunctionEnd

Function .onInit
  ${IfNot} ${AtLeastWin10}
    MessageBox MB_ICONSTOP "램지기는 윈도우 10 이상에서 실행됩니다." /SD IDOK
    Abort
  ${EndIf}

  ; 이미 설치되어 있으면 사용자가 꺼 둔 항목을 다시 켜지 않습니다.
  ${If} ${FileExists} "$INSTDIR\RamJigi.exe"
    ReadRegStr $0 HKCU "${RUN}" "RamJigi"
    ${If} $0 == ""
      !insertmacro UnselectSection ${SEC_AUTO}
    ${EndIf}
    ${IfNot} ${FileExists} "$DESKTOP\램지기.lnk"
      !insertmacro UnselectSection ${SEC_DESKTOP}
    ${EndIf}
  ${EndIf}
FunctionEnd

Section "Uninstall"
  ExecWait '"$INSTDIR\RamJigi.exe" --quit'
  Delete "$INSTDIR\RamJigi.exe"
  Delete "$INSTDIR\Uninstall.exe"
  RMDir "$INSTDIR"
  Delete "$SMPROGRAMS\램지기.lnk"
  Delete "$DESKTOP\램지기.lnk"
  DeleteRegValue HKCU "${RUN}" "RamJigi"
  DeleteRegKey HKCU "${UNINST}"
  DeleteRegKey HKCU "Software\RamJigi"
SectionEnd
