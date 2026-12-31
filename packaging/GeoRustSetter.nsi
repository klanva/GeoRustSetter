Unicode true
!include "MUI2.nsh"
!include "x64.nsh"
!define VERSION "0.2.0"
!define APP "GeoRustSetter"
!define KEY "Software\Microsoft\Windows\CurrentVersion\Uninstall\GeoRustSetter"
Name "${APP} ${VERSION}"
OutFile "..\dist\release-v${VERSION}\GeoRustSetter_${VERSION}_x64-setup.exe"
InstallDir "$PROGRAMFILES64\GeoRustSetter"
RequestExecutionLevel admin
SetCompressor /SOLID lzma
VIProductVersion "0.2.0.0"
VIAddVersionKey "ProductName" "${APP}"
VIAddVersionKey "FileDescription" "GeoRustSetter Windows x64 Setup"
VIAddVersionKey "FileVersion" "${VERSION}"
VIAddVersionKey "LegalCopyright" "Copyright 2026 klanva"
!define MUI_ICON "..\crates\grs-desktop\icons\icon.ico"
!define MUI_ABORTWARNING
!insertmacro MUI_PAGE_WELCOME
!insertmacro MUI_PAGE_DIRECTORY
!insertmacro MUI_PAGE_COMPONENTS
!insertmacro MUI_PAGE_INSTFILES
!insertmacro MUI_PAGE_FINISH
!insertmacro MUI_UNPAGE_CONFIRM
!insertmacro MUI_UNPAGE_INSTFILES
!insertmacro MUI_LANGUAGE "Russian"
!insertmacro MUI_LANGUAGE "English"
LangString DesktopShortcut ${LANG_RUSSIAN} "Ярлык на рабочем столе"
LangString DesktopShortcut ${LANG_ENGLISH} "Desktop shortcut"
LangString Unsupported ${LANG_RUSSIAN} "Требуется 64-разрядная Windows."
LangString Unsupported ${LANG_ENGLISH} "64-bit Windows is required."

Function .onInit
  ${IfNot} ${RunningX64}
    MessageBox MB_ICONSTOP "$(Unsupported)"
    Abort
  ${EndIf}
  SetRegView 64
  ReadRegStr $0 HKLM "${KEY}" "InstallLocation"
  ${If} $0 != ""
    StrCpy $INSTDIR $0
  ${EndIf}
FunctionEnd

Section "GeoRustSetter" Main
  SectionIn RO
  SetShellVarContext all
  SetOutPath "$INSTDIR"
  File /oname=GeoRustSetter.exe "..\target\release\grs-desktop.exe"
  File /oname=georustsetter-cli.exe "..\target\release\georustsetter.exe"
  File "..\LICENSE"
  File "..\README.md"
  File /oname=README.en.md "..\docs\en\README.md"
  SetOutPath "$INSTDIR\data\geonames"
  File "..\data\geonames\countryInfo.txt"
  File "..\data\geonames\admin1CodesASCII.txt"
  File "..\data\geonames\cities5000.txt"
  File "..\data\geonames\geonames_ru.tsv"
  File "..\data\geonames\NOTICE.txt"
  SetOutPath "$INSTDIR"
  WriteUninstaller "$INSTDIR\Uninstall.exe"
  CreateShortcut "$SMPROGRAMS\GeoRustSetter.lnk" "$INSTDIR\GeoRustSetter.exe"
  WriteRegStr HKLM "${KEY}" "DisplayName" "GeoRustSetter"
  WriteRegStr HKLM "${KEY}" "DisplayVersion" "${VERSION}"
  WriteRegStr HKLM "${KEY}" "Publisher" "klanva"
  WriteRegStr HKLM "${KEY}" "InstallLocation" "$INSTDIR"
  WriteRegStr HKLM "${KEY}" "DisplayIcon" "$INSTDIR\GeoRustSetter.exe"
  WriteRegStr HKLM "${KEY}" "UninstallString" '"$INSTDIR\Uninstall.exe"'
  WriteRegDWORD HKLM "${KEY}" "NoModify" 1
  WriteRegDWORD HKLM "${KEY}" "NoRepair" 1
SectionEnd

Section /o "$(DesktopShortcut)"
  SetShellVarContext all
  CreateShortcut "$DESKTOP\GeoRustSetter.lnk" "$INSTDIR\GeoRustSetter.exe"
SectionEnd

Section "Uninstall"
  SetRegView 64
  SetShellVarContext all
  Delete "$SMPROGRAMS\GeoRustSetter.lnk"
  Delete "$DESKTOP\GeoRustSetter.lnk"
  Delete "$INSTDIR\GeoRustSetter.exe"
  Delete "$INSTDIR\georustsetter-cli.exe"
  Delete "$INSTDIR\LICENSE"
  Delete "$INSTDIR\README.md"
  Delete "$INSTDIR\README.en.md"
  Delete "$INSTDIR\data\geonames\countryInfo.txt"
  Delete "$INSTDIR\data\geonames\admin1CodesASCII.txt"
  Delete "$INSTDIR\data\geonames\cities5000.txt"
  Delete "$INSTDIR\data\geonames\geonames_ru.tsv"
  Delete "$INSTDIR\data\geonames\NOTICE.txt"
  RMDir "$INSTDIR\data\geonames"
  RMDir "$INSTDIR\data"
  Delete "$INSTDIR\Uninstall.exe"
  RMDir "$INSTDIR"
  DeleteRegKey HKLM "${KEY}"
SectionEnd
