; DevSuite installer (NSIS 3, Modern UI 2). Built by scripts\build.ps1 -Installer:
;   makensis /DVERSION=0.2.0 /DSRCDIR=<folder with the exes> /DOUTFILE=<setup.exe> installer\devsuite.nsi
; Per-user install (no administrator rights needed), like the VS Code user installer.

Unicode true
ManifestDPIAware true
SetCompressor /SOLID lzma

!ifndef VERSION
  !define VERSION "0.0.0"
!endif
!ifndef SRCDIR
  !error "SRCDIR (folder with devsuite.exe, relay-server.exe, ...) is required"
!endif
!ifndef OUTFILE
  !define OUTFILE "DevSuite-${VERSION}-setup.exe"
!endif

!define APPNAME "DevSuite"
!define PUBLISHER "DevSuite"
!define EXE "devsuite.exe"
!define UNINSTKEY "Software\Microsoft\Windows\CurrentVersion\Uninstall\DevSuite"
!define ICON "${__FILEDIR__}\..\crates\desktop\icons\icon.ico"

Name "${APPNAME}"
OutFile "${OUTFILE}"
InstallDir "$LOCALAPPDATA\Programs\${APPNAME}"
InstallDirRegKey HKCU "Software\${APPNAME}" "InstallDir"
RequestExecutionLevel user
BrandingText "${APPNAME} ${VERSION}"

VIProductVersion "${VERSION}.0"
VIAddVersionKey /LANG=0 "ProductName" "${APPNAME}"
VIAddVersionKey /LANG=0 "FileDescription" "${APPNAME} Setup"
VIAddVersionKey /LANG=0 "FileVersion" "${VERSION}"
VIAddVersionKey /LANG=0 "ProductVersion" "${VERSION}"
VIAddVersionKey /LANG=0 "CompanyName" "${PUBLISHER}"
VIAddVersionKey /LANG=0 "LegalCopyright" "MIT"

!include "MUI2.nsh"
!include "LogicLib.nsh"

!define MUI_ICON "${ICON}"
!define MUI_UNICON "${ICON}"
!define MUI_ABORTWARNING
!define MUI_LANGDLL_REGISTRY_ROOT HKCU
!define MUI_LANGDLL_REGISTRY_KEY "Software\${APPNAME}"
!define MUI_LANGDLL_REGISTRY_VALUENAME "InstallerLanguage"
!define MUI_FINISHPAGE_RUN "$INSTDIR\${EXE}"

!insertmacro MUI_PAGE_WELCOME
!insertmacro MUI_PAGE_LICENSE "${__FILEDIR__}\LICENSE.txt"
!insertmacro MUI_PAGE_DIRECTORY
!insertmacro MUI_PAGE_COMPONENTS
!insertmacro MUI_PAGE_INSTFILES
!insertmacro MUI_PAGE_FINISH

!insertmacro MUI_UNPAGE_CONFIRM
!insertmacro MUI_UNPAGE_INSTFILES

!insertmacro MUI_LANGUAGE "English"
!insertmacro MUI_LANGUAGE "Vietnamese"
!insertmacro MUI_RESERVEFILE_LANGDLL

LangString SecApp ${LANG_ENGLISH} "DevSuite (required)"
LangString SecApp ${LANG_VIETNAMESE} "DevSuite (bắt buộc)"
LangString SecDesktop ${LANG_ENGLISH} "Desktop shortcut"
LangString SecDesktop ${LANG_VIETNAMESE} "Lối tắt trên Desktop"
LangString SecWeb ${LANG_ENGLISH} "Browser mode shortcut (DevSuite Web)"
LangString SecWeb ${LANG_VIETNAMESE} "Lối tắt chế độ trình duyệt (DevSuite Web)"
LangString NoWebView ${LANG_ENGLISH} "Microsoft Edge WebView2 Runtime was not found. DevSuite needs it to show its window.$\r$\n$\r$\nOpen the download page now?"
LangString NoWebView ${LANG_VIETNAMESE} "Không tìm thấy Microsoft Edge WebView2 Runtime. DevSuite cần nó để hiển thị cửa sổ.$\r$\n$\r$\nMở trang tải về ngay?"
LangString AskData ${LANG_ENGLISH} "Also delete DevSuite data (settings, API client collections, review notes) in $APPDATA\DevSuite?"
LangString AskData ${LANG_VIETNAMESE} "Xoá luôn dữ liệu DevSuite (cài đặt, collection API, ghi chú review) trong $APPDATA\DevSuite?"
LangString WebName ${LANG_ENGLISH} "DevSuite Web (browser)"
LangString WebName ${LANG_VIETNAMESE} "DevSuite Web (trình duyệt)"

Function .onInit
  !insertmacro MUI_LANGDLL_DISPLAY
FunctionEnd

Function un.onInit
  !insertmacro MUI_UNGETLANGUAGE
FunctionEnd

; Close running copies so their files can be replaced / removed.
!macro CloseApp
  nsExec::Exec 'taskkill /F /IM devsuite.exe /T'
  nsExec::Exec 'taskkill /F /IM devsuite-web.exe /T'
  Sleep 300
!macroend

Section "!$(SecApp)" SEC_APP
  SectionIn RO
  !insertmacro CloseApp
  SetOutPath "$INSTDIR"
  File "${SRCDIR}\devsuite.exe"
  File "${SRCDIR}\devsuite-web.exe"
  File "${SRCDIR}\relay-server.exe"
  File "${SRCDIR}\WebView2Loader.dll"
  File "/oname=devsuite.ico" "${ICON}"
  File "/oname=README.md" "${__FILEDIR__}\..\README.md"
  File "/oname=README.vi.md" "${__FILEDIR__}\..\README.vi.md"
  SetOutPath "$INSTDIR\docs"
  File /r "${__FILEDIR__}\..\docs\*.md"
  SetOutPath "$INSTDIR"

  CreateDirectory "$SMPROGRAMS\${APPNAME}"
  CreateShortcut "$SMPROGRAMS\${APPNAME}\${APPNAME}.lnk" "$INSTDIR\${EXE}" "" "$INSTDIR\devsuite.ico"
  CreateShortcut "$SMPROGRAMS\${APPNAME}\Uninstall ${APPNAME}.lnk" "$INSTDIR\uninstall.exe"

  WriteUninstaller "$INSTDIR\uninstall.exe"
  WriteRegStr HKCU "Software\${APPNAME}" "InstallDir" "$INSTDIR"
  WriteRegStr HKCU "${UNINSTKEY}" "DisplayName" "${APPNAME}"
  WriteRegStr HKCU "${UNINSTKEY}" "DisplayVersion" "${VERSION}"
  WriteRegStr HKCU "${UNINSTKEY}" "Publisher" "${PUBLISHER}"
  WriteRegStr HKCU "${UNINSTKEY}" "DisplayIcon" "$INSTDIR\devsuite.ico"
  WriteRegStr HKCU "${UNINSTKEY}" "InstallLocation" "$INSTDIR"
  WriteRegStr HKCU "${UNINSTKEY}" "UninstallString" '"$INSTDIR\uninstall.exe"'
  WriteRegStr HKCU "${UNINSTKEY}" "QuietUninstallString" '"$INSTDIR\uninstall.exe" /S'
  WriteRegDWORD HKCU "${UNINSTKEY}" "NoModify" 1
  WriteRegDWORD HKCU "${UNINSTKEY}" "NoRepair" 1

  ; WebView2 is part of Windows 11 and current Windows 10; offer the download if it is missing.
  ReadRegStr $0 HKLM "SOFTWARE\WOW6432Node\Microsoft\EdgeUpdate\Clients\{F3017226-FE2A-4295-8BDF-00C3A9A7E4C5}" "pv"
  ${If} $0 == ""
    ReadRegStr $0 HKCU "Software\Microsoft\EdgeUpdate\Clients\{F3017226-FE2A-4295-8BDF-00C3A9A7E4C5}" "pv"
  ${EndIf}
  ${If} $0 == ""
  ${OrIf} $0 == "0.0.0.0"
    IfSilent +3
    MessageBox MB_YESNO|MB_ICONEXCLAMATION "$(NoWebView)" IDNO +2
    ExecShell "open" "https://developer.microsoft.com/microsoft-edge/webview2/"
  ${EndIf}
SectionEnd

Section "$(SecDesktop)" SEC_DESKTOP
  CreateShortcut "$DESKTOP\${APPNAME}.lnk" "$INSTDIR\${EXE}" "" "$INSTDIR\devsuite.ico"
SectionEnd

Section /o "$(SecWeb)" SEC_WEB
  CreateShortcut "$SMPROGRAMS\${APPNAME}\$(WebName).lnk" "$INSTDIR\devsuite-web.exe" "" "$INSTDIR\devsuite.ico"
SectionEnd

Section "Uninstall"
  !insertmacro CloseApp
  Delete "$INSTDIR\devsuite.exe"
  Delete "$INSTDIR\devsuite-web.exe"
  Delete "$INSTDIR\relay-server.exe"
  Delete "$INSTDIR\WebView2Loader.dll"
  Delete "$INSTDIR\devsuite.ico"
  Delete "$INSTDIR\README.md"
  Delete "$INSTDIR\README.vi.md"
  RMDir /r "$INSTDIR\docs"
  Delete "$INSTDIR\uninstall.exe"
  RMDir "$INSTDIR"
  Delete "$DESKTOP\${APPNAME}.lnk"
  RMDir /r "$SMPROGRAMS\${APPNAME}"
  DeleteRegKey HKCU "${UNINSTKEY}"
  DeleteRegKey HKCU "Software\${APPNAME}"
  IfSilent done
  MessageBox MB_YESNO|MB_ICONQUESTION|MB_DEFBUTTON2 "$(AskData)" IDNO done
  RMDir /r "$APPDATA\DevSuite"
  done:
SectionEnd
