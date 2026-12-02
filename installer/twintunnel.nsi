; TwinTunnel installer: per-user, no admin rights needed to install.
Unicode true
!include "MUI2.nsh"
!include "LogicLib.nsh"

!define APP "TwinTunnel"
!define VERSION "0.1.1"
!define EXE "twintunnel.exe"
!define UNINST_KEY "Software\Microsoft\Windows\CurrentVersion\Uninstall\${APP}"

Name "${APP}"
OutFile "${OUTDIR}\TwinTunnel-${VERSION}-setup.exe"
InstallDir "$LOCALAPPDATA\Programs\${APP}"
InstallDirRegKey HKCU "Software\${APP}" "InstallDir"
RequestExecutionLevel user
SetCompressor /SOLID lzma
BrandingText "${APP} ${VERSION}"

!define MUI_ICON "twintunnel.ico"
!define MUI_UNICON "twintunnel.ico"
!define MUI_ABORTWARNING
!define MUI_FINISHPAGE_RUN "$INSTDIR\${EXE}"
!define MUI_FINISHPAGE_RUN_TEXT "Start TwinTunnel"

!insertmacro MUI_PAGE_WELCOME
!insertmacro MUI_PAGE_LICENSE "LICENSE.txt"
!insertmacro MUI_PAGE_DIRECTORY
!insertmacro MUI_PAGE_INSTFILES
!insertmacro MUI_PAGE_FINISH
!insertmacro MUI_UNPAGE_CONFIRM
!insertmacro MUI_UNPAGE_INSTFILES
!insertmacro MUI_LANGUAGE "English"

VIProductVersion "${VERSION}.0"
VIAddVersionKey "ProductName" "${APP}"
VIAddVersionKey "FileDescription" "${APP} installer"
VIAddVersionKey "FileVersion" "${VERSION}"
VIAddVersionKey "ProductVersion" "${VERSION}"
VIAddVersionKey "LegalCopyright" "MIT"


; Closes a running copy so its files can be replaced. It's asked through its inbox first, so it
; shuts down properly (Whole PC mode takes its routes down); force only if it doesn't.
!macro CloseApp
  nsExec::ExecToStack 'cmd /c tasklist /FI "IMAGENAME eq ${EXE}" /NH | find /I "${EXE}"'
  Pop $7
  Pop $6
  ${If} $7 == 0
    FileOpen $9 "$APPDATA\app.twintunnel\inbox.txt" a
    ${If} $9 != ""
      FileSeek $9 0 END
      FileWrite $9 "quit$\r$\n"
      FileClose $9
    ${EndIf}
    StrCpy $8 0
    ${Do}
      Sleep 500
      nsExec::ExecToStack 'cmd /c tasklist /FI "IMAGENAME eq ${EXE}" /NH | find /I "${EXE}"'
      Pop $7
      Pop $6
      ${If} $7 != 0
        ${Break}
      ${EndIf}
      IntOp $8 $8 + 1
      ${If} $8 >= 24
        nsExec::Exec 'taskkill /IM ${EXE} /F'
        Sleep 800
        nsExec::ExecToStack 'cmd /c tasklist /FI "IMAGENAME eq ${EXE}" /NH | find /I "${EXE}"'
        Pop $7
        Pop $6
        ${If} $7 == 0
          ; it runs with administrator rights, so closing it needs them too
          ExecShellWait "runas" "taskkill.exe" "/IM ${EXE} /F" SW_HIDE
          Sleep 800
        ${EndIf}
        ${Break}
      ${EndIf}
    ${Loop}
  ${EndIf}
  ; nothing left for a copy that isn't running (a stale "quit" would close the next one)
  Delete "$APPDATA\app.twintunnel\inbox.txt"
!macroend

Function .onInit
  ; The UI runs on Microsoft Edge WebView2, built into Windows 11 and most Windows 10 PCs.
  ReadRegStr $0 HKLM "SOFTWARE\WOW6432Node\Microsoft\EdgeUpdate\Clients\{F3017226-FE2A-4295-8BDF-00C3A9A7E4C5}" "pv"
  ReadRegStr $1 HKCU "Software\Microsoft\EdgeUpdate\Clients\{F3017226-FE2A-4295-8BDF-00C3A9A7E4C5}" "pv"
  ${If} $0 == ""
  ${AndIf} $1 == ""
    MessageBox MB_YESNO|MB_ICONINFORMATION "TwinTunnel needs the Microsoft Edge WebView2 Runtime, which this PC doesn't seem to have.$\n$\nOpen Microsoft's download page now? (Install it, then run this installer again.)" IDNO +2
    ExecShell "open" "https://developer.microsoft.com/microsoft-edge/webview2/#download"
    Abort
  ${EndIf}
FunctionEnd

Section "Install"
  !insertmacro CloseApp
  SetOutPath "$INSTDIR"
  File "${EXE}"
  File "wintun.dll"
  File "wintun-LICENSE.txt"
  File "LICENSE.txt"
  File "THIRD-PARTY-NOTICES.txt"
  File "README.txt"
  ; the browser extension, loaded from here (Settings > Browser extension shows where)
  SetOutPath "$INSTDIR\extension\chrome"
  File /r "extension\chrome\*.*"
  SetOutPath "$INSTDIR\extension\firefox"
  File /r "extension\firefox\*.*"
  SetOutPath "$INSTDIR"
  WriteUninstaller "$INSTDIR\uninstall.exe"

  CreateDirectory "$SMPROGRAMS\${APP}"
  CreateShortcut "$SMPROGRAMS\${APP}\${APP}.lnk" "$INSTDIR\${EXE}"
  CreateShortcut "$DESKTOP\${APP}.lnk" "$INSTDIR\${EXE}"

  WriteRegStr HKCU "Software\${APP}" "InstallDir" "$INSTDIR"
  WriteRegStr HKCU "${UNINST_KEY}" "DisplayName" "${APP}"
  WriteRegStr HKCU "${UNINST_KEY}" "DisplayVersion" "${VERSION}"
  WriteRegStr HKCU "${UNINST_KEY}" "Publisher" "TwinTunnel"
  WriteRegStr HKCU "${UNINST_KEY}" "DisplayIcon" "$INSTDIR\${EXE}"
  WriteRegStr HKCU "${UNINST_KEY}" "UninstallString" '"$INSTDIR\uninstall.exe"'
  WriteRegStr HKCU "${UNINST_KEY}" "InstallLocation" "$INSTDIR"
  WriteRegDWORD HKCU "${UNINST_KEY}" "NoModify" 1
  WriteRegDWORD HKCU "${UNINST_KEY}" "NoRepair" 1
SectionEnd

Section "Uninstall"
  !insertmacro CloseApp
  ; the "ask once" administrator tasks (removing them needs administrator rights)
  nsExec::ExecToStack 'schtasks /query /tn "TwinTunnel"'
  Pop $7
  Pop $6
  ${If} $7 == 0
    ExecShellWait "runas" "cmd.exe" '/c schtasks /delete /tn "TwinTunnel" /f & schtasks /delete /tn "TwinTunnel at sign-in" /f' SW_HIDE
  ${EndIf}
  Delete "$INSTDIR\${EXE}"
  Delete "$INSTDIR\wintun.dll"
  Delete "$INSTDIR\wintun-LICENSE.txt"
  Delete "$INSTDIR\LICENSE.txt"
  Delete "$INSTDIR\THIRD-PARTY-NOTICES.txt"
  Delete "$INSTDIR\README.txt"
  Delete "$INSTDIR\uninstall.exe"
  RMDir /r "$INSTDIR\extension"
  RMDir "$INSTDIR"
  Delete "$SMPROGRAMS\${APP}\${APP}.lnk"
  RMDir "$SMPROGRAMS\${APP}"
  Delete "$DESKTOP\${APP}.lnk"
  DeleteRegKey HKCU "${UNINST_KEY}"
  DeleteRegKey HKCU "Software\${APP}"
  ; magnet links and .torrent files: hand them back only if they still point at TwinTunnel
  DeleteRegKey HKCU "Software\Classes\TwinTunnel.Torrent"
  DeleteRegKey HKCU "Software\Classes\TwinTunnel.Magnet"
  DeleteRegValue HKCU "Software\RegisteredApplications" "TwinTunnel"
  DeleteRegValue HKCU "Software\Classes\.torrent\OpenWithProgids" "TwinTunnel.Torrent"
  ReadRegStr $0 HKCU "Software\Classes\magnet\shell\open\command" ""
  StrCmp $0 '"$INSTDIR\${EXE}" "%1"' 0 +2
    DeleteRegKey HKCU "Software\Classes\magnet"
  ReadRegStr $0 HKCU "Software\Classes\.torrent" ""
  StrCmp $0 "TwinTunnel.Torrent" 0 +2
    DeleteRegValue HKCU "Software\Classes\.torrent" ""
  System::Call 'shell32::SHChangeNotify(i 0x08000000, i 0, p 0, p 0)'
  ; Settings and tunnel keys in %APPDATA%\app.twintunnel are kept, so reinstalling keeps your networks.
SectionEnd
