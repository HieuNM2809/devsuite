; DevSuite installer (NSIS 3, Modern UI 2). Built by scripts\build.ps1 -Installer:
;   makensis /INPUTCHARSET UTF8 /DVERSION=0.2.0 /DSRCDIR=<folder with the exes> /DOUTFILE=<setup.exe> installer\devsuite.nsi
; Per-user install (no administrator rights needed), like the VS Code user installer.

Unicode true
ManifestDPIAware true
SetCompressor /SOLID lzma

!ifndef VERSION
  !define VERSION "0.0.0"
!endif
!ifndef SRCDIR
  !error "SRCDIR (folder with devsuite.exe, devsuite-native.exe, relay-server.exe, ...) is required"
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
!include "Sections.nsh"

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
LangString AskData ${LANG_ENGLISH} "Also delete DevSuite data (settings, notes, API client collections, saved servers, review comments) in $APPDATA\DevSuite? This cannot be undone."
LangString AskData ${LANG_VIETNAMESE} "Xoá luôn dữ liệu DevSuite (cài đặt, ghi chú, collection API, máy chủ đã lưu, nhận xét review) trong $APPDATA\DevSuite? Không thể hoàn tác."
LangString AskClose ${LANG_ENGLISH} "DevSuite is running and has to be closed first. Commands running in its terminals will stop.$\r$\n$\r$\nSave your work, then choose OK to close it."
LangString AskClose ${LANG_VIETNAMESE} "DevSuite đang chạy và cần được đóng trước. Các lệnh đang chạy trong terminal của nó sẽ dừng.$\r$\n$\r$\nHãy lưu công việc, rồi chọn OK để đóng."
LangString StillOpen ${LANG_ENGLISH} "DevSuite is still running, or its files are in use. Close it yourself, then choose Retry."
LangString StillOpen ${LANG_VIETNAMESE} "DevSuite vẫn đang chạy, hoặc tệp của nó đang được dùng. Hãy tự đóng DevSuite, rồi chọn Thử lại."
LangString InUse ${LANG_ENGLISH} "Stopped: DevSuite is still running. Nothing was changed."
LangString InUse ${LANG_VIETNAMESE} "Đã dừng: DevSuite vẫn đang chạy. Chưa có gì thay đổi."
LangString WebName ${LANG_ENGLISH} "DevSuite Web (browser)"
LangString WebName ${LANG_VIETNAMESE} "DevSuite Web (trình duyệt)"

; Both names of the browser shortcut: an upgrade may run in the other language.
!define WEBLINK_EN "$SMPROGRAMS\${APPNAME}\DevSuite Web (browser).lnk"
!define WEBLINK_VI "$SMPROGRAMS\${APPNAME}\DevSuite Web (trình duyệt).lnk"

Function un.onInit
  !insertmacro MUI_UNGETLANGUAGE
FunctionEnd

; Sets $0 to 1 when a program file cannot be opened for writing, as while it runs.
!macro TestLock FILE
  ${If} ${FileExists} "$INSTDIR\${FILE}"
    ClearErrors
    FileOpen $1 "$INSTDIR\${FILE}" a
    ${If} ${Errors}
      StrCpy $0 1
    ${Else}
      FileClose $1
    ${EndIf}
  ${EndIf}
!macroend

; Closes the copies running from $INSTDIR (never one from another folder) so their files can be
; replaced / removed. The windows are asked to close, not killed: the app saves its state on exit.
; If it stays open, setup stops before changing any file (exit code 2 in silent mode).
!macro CloseAppFunctions un
Function ${un}TestInUse
  StrCpy $0 0
  !insertmacro TestLock "devsuite.exe"
  !insertmacro TestLock "devsuite-native.exe"
  !insertmacro TestLock "devsuite-web.exe"
  !insertmacro TestLock "relay-server.exe"
  !insertmacro TestLock "WebView2Loader.dll"
  ClearErrors
FunctionEnd

Function ${un}CloseApp
  Call ${un}TestInUse
  ${If} $0 == 0
    Return
  ${EndIf}
  ${IfNot} ${Silent}
    MessageBox MB_OKCANCEL|MB_ICONEXCLAMATION "$(AskClose)" IDOK +2
    Abort "$(InUse)"
  ${EndIf}
  ; The folder goes through the environment, so no character in it can break the command.
  System::Call 'kernel32::SetEnvironmentVariable(t "DEVSUITE_DIR", t "$INSTDIR")'
  ; Setup is 32-bit: only the 64-bit PowerShell can read the path of 64-bit processes.
  StrCpy $1 "$WINDIR\Sysnative\WindowsPowerShell\v1.0\powershell.exe"
  ${IfNot} ${FileExists} "$1"
    StrCpy $1 "$SYSDIR\WindowsPowerShell\v1.0\powershell.exe"
  ${EndIf}
  ; Up to 30 s for a normal exit (it may write a backup); the two windowless servers are ended only once no app window is left.
  nsExec::Exec `"$1" -NoProfile -NonInteractive -Command "$$d=$$env:DEVSUITE_DIR.TrimEnd('\')+'\'; $$s='devsuite-web','relay-server'; function Get-Own{Get-Process -Name (@('devsuite','devsuite-native')+$$s) -ErrorAction SilentlyContinue|Where-Object{$$_.Path -and $$_.Path.StartsWith($$d,'OrdinalIgnoreCase')}}; Get-Own|Where-Object{$$_.Name -ne 'relay-server'}|ForEach-Object{taskkill /PID $$_.Id}; for($$i=0;$$i -lt 150 -and (Get-Own);$$i++){Start-Sleep -Milliseconds 200}; if(-not (Get-Own|Where-Object{$$s -notcontains $$_.Name})){Get-Own|ForEach-Object{taskkill /F /T /PID $$_.Id}}"`
  Pop $1
  Sleep 500
  Call ${un}TestInUse
  ${While} $0 != 0
    ${If} ${Silent}
      Abort "$(InUse)"
    ${EndIf}
    MessageBox MB_RETRYCANCEL|MB_ICONEXCLAMATION "$(StillOpen)" IDRETRY +2
    Abort "$(InUse)"
    Call ${un}TestInUse
  ${EndWhile}
FunctionEnd
!macroend
!insertmacro CloseAppFunctions ""
!insertmacro CloseAppFunctions "un."

Section "!$(SecApp)" SEC_APP
  SectionIn RO
  Call CloseApp
  SetOutPath "$INSTDIR"
  File "${SRCDIR}\devsuite.exe"
  File "${SRCDIR}\devsuite-native.exe"
  File "${SRCDIR}\devsuite-web.exe"
  File "${SRCDIR}\relay-server.exe"
  File "${SRCDIR}\WebView2Loader.dll"
  File "/oname=devsuite.ico" "${ICON}"
  File "/oname=README.md" "${__FILEDIR__}\..\README.md"
  File "/oname=README.vi.md" "${__FILEDIR__}\..\README.vi.md"
  SetOutPath "$INSTDIR\docs"
  ; One by one, as the uninstaller removes them.
  File "${__FILEDIR__}\..\docs\CHANGELOG.md"
  File "${__FILEDIR__}\..\docs\CHANGELOG.vi.md"
  File "${__FILEDIR__}\..\docs\native-ui.md"
  File "${__FILEDIR__}\..\docs\user-guide.en.md"
  File "${__FILEDIR__}\..\docs\user-guide.vi.md"
  SetOutPath "$INSTDIR"

  CreateDirectory "$SMPROGRAMS\${APPNAME}"
  CreateShortcut "$SMPROGRAMS\${APPNAME}\${APPNAME}.lnk" "$INSTDIR\${EXE}" "" "$INSTDIR\devsuite.ico"
  CreateShortcut "$SMPROGRAMS\${APPNAME}\${APPNAME} Native.lnk" "$INSTDIR\devsuite-native.exe" "" "$INSTDIR\devsuite.ico"
  ; Made again below when the browser shortcut is ticked.
  Delete "${WEBLINK_EN}"
  Delete "${WEBLINK_VI}"
  CreateShortcut "$SMPROGRAMS\${APPNAME}\Uninstall ${APPNAME}.lnk" "$INSTDIR\uninstall.exe"

  WriteUninstaller "$INSTDIR\uninstall.exe"
  WriteRegStr HKCU "Software\${APPNAME}" "InstallDir" "$INSTDIR"
  ; The wizard page saves this too, but not in silent mode; without it the uninstaller asks.
  WriteRegStr HKCU "Software\${APPNAME}" "InstallerLanguage" $LANGUAGE
  WriteRegStr HKCU "${UNINSTKEY}" "DisplayName" "${APPNAME}"
  WriteRegStr HKCU "${UNINSTKEY}" "DisplayVersion" "${VERSION}"
  WriteRegStr HKCU "${UNINSTKEY}" "Publisher" "${PUBLISHER}"
  WriteRegStr HKCU "${UNINSTKEY}" "DisplayIcon" "$INSTDIR\devsuite.ico"
  WriteRegStr HKCU "${UNINSTKEY}" "InstallLocation" "$INSTDIR"
  WriteRegStr HKCU "${UNINSTKEY}" "UninstallString" '"$INSTDIR\uninstall.exe"'
  WriteRegStr HKCU "${UNINSTKEY}" "QuietUninstallString" '"$INSTDIR\uninstall.exe" /S'
  WriteRegDWORD HKCU "${UNINSTKEY}" "NoModify" 1
  WriteRegDWORD HKCU "${UNINSTKEY}" "NoRepair" 1
  SectionGetSize ${SEC_APP} $0
  WriteRegDWORD HKCU "${UNINSTKEY}" "EstimatedSize" $0

  ; WebView2 is part of Windows 11 and current Windows 10; offer the download if it is missing.
  ReadRegStr $0 HKLM "SOFTWARE\WOW6432Node\Microsoft\EdgeUpdate\Clients\{F3017226-FE2A-4295-8BDF-00C3A9A7E4C5}" "pv"
  ${If} $0 == ""
    ReadRegStr $0 HKCU "Software\Microsoft\EdgeUpdate\Clients\{F3017226-FE2A-4295-8BDF-00C3A9A7E4C5}" "pv"
  ${EndIf}
  ${If} $0 == ""
  ${OrIf} $0 == "0.0.0.0"
    ${IfNot} ${Silent}
      MessageBox MB_YESNO|MB_ICONEXCLAMATION "$(NoWebView)" IDNO +2
      ExecShell "open" "https://developer.microsoft.com/microsoft-edge/webview2/"
    ${EndIf}
  ${EndIf}
SectionEnd

Section "$(SecDesktop)" SEC_DESKTOP
  CreateShortcut "$DESKTOP\${APPNAME}.lnk" "$INSTDIR\${EXE}" "" "$INSTDIR\devsuite.ico"
SectionEnd

Section /o "$(SecWeb)" SEC_WEB
  CreateShortcut "$SMPROGRAMS\${APPNAME}\$(WebName).lnk" "$INSTDIR\devsuite-web.exe" "" "$INSTDIR\devsuite.ico"
SectionEnd

; After the sections, whose ids it needs.
Function .onInit
  !insertmacro MUI_LANGDLL_DISPLAY
  ; Upgrade: keep the shortcuts as the user has them now, also in silent mode.
  ReadRegStr $0 HKCU "Software\${APPNAME}" "InstallDir"
  ${If} $0 != ""
  ${AndIf} ${FileExists} "$0\uninstall.exe"
    ${IfNot} ${FileExists} "$DESKTOP\${APPNAME}.lnk"
      !insertmacro UnselectSection ${SEC_DESKTOP}
    ${EndIf}
    ${If} ${FileExists} "${WEBLINK_EN}"
    ${OrIf} ${FileExists} "${WEBLINK_VI}"
      !insertmacro SelectSection ${SEC_WEB}
    ${EndIf}
  ${EndIf}
FunctionEnd

Section "Uninstall"
  Call un.CloseApp
  Delete "$INSTDIR\devsuite.exe"
  Delete "$INSTDIR\devsuite-native.exe"
  Delete "$INSTDIR\devsuite-web.exe"
  Delete "$INSTDIR\relay-server.exe"
  Delete "$INSTDIR\WebView2Loader.dll"
  Delete "$INSTDIR\devsuite.ico"
  Delete "$INSTDIR\README.md"
  Delete "$INSTDIR\README.vi.md"
  ; Only our own files: DevSuite may have been installed into a folder that holds other things.
  Delete "$INSTDIR\docs\CHANGELOG.md"
  Delete "$INSTDIR\docs\CHANGELOG.vi.md"
  Delete "$INSTDIR\docs\native-ui.md"
  Delete "$INSTDIR\docs\user-guide.en.md"
  Delete "$INSTDIR\docs\user-guide.vi.md"
  RMDir "$INSTDIR\docs"
  Delete "$INSTDIR\uninstall.exe"
  RMDir "$INSTDIR"
  Delete "$DESKTOP\${APPNAME}.lnk"
  RMDir /r "$SMPROGRAMS\${APPNAME}"
  DeleteRegKey HKCU "${UNINSTKEY}"
  DeleteRegKey HKCU "Software\${APPNAME}"
  IfSilent done
  MessageBox MB_YESNO|MB_ICONQUESTION|MB_DEFBUTTON2 "$(AskData)" IDNO done
  RMDir /r "$APPDATA\DevSuite"
  ; WebView storage of devsuite.exe: UI settings, recent folders, review comments.
  RMDir /r "$LOCALAPPDATA\dev.devsuite.app"
  done:
SectionEnd
