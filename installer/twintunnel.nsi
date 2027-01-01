; TwinTunnel uses a protected installation folder and keeps settings per user.
Unicode true
!include "MUI2.nsh"
!include "LogicLib.nsh"
!include "x64.nsh"
!include "extension-files.nsh"

!define APP "TwinTunnel"
!define VERSION "0.3.2"
!define EXE "twintunnel.exe"
!define UNINST_KEY "Software\Microsoft\Windows\CurrentVersion\Uninstall\${APP}"
Var SetupResult
Var Scheduler

Name "${APP}"
OutFile "${OUTDIR}\TwinTunnel-${VERSION}-setup.exe"
InstallDir "$PROGRAMFILES64\${APP}"
RequestExecutionLevel admin
SetCompressor /SOLID lzma
BrandingText "${APP} ${VERSION}"

!define MUI_ICON "twintunnel.ico"
!define MUI_UNICON "twintunnel.ico"
!define MUI_ABORTWARNING
!define MUI_FINISHPAGE_RUN
!define MUI_FINISHPAGE_RUN_FUNCTION StartApp
!define MUI_FINISHPAGE_RUN_TEXT "Start TwinTunnel"

!insertmacro MUI_PAGE_WELCOME
!insertmacro MUI_PAGE_LICENSE "LICENSE.txt"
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


; Ask the running app to take its routes down before replacing it.
!macro AppRunning
  nsExec::ExecToStack /TIMEOUT=2000 '"$SYSDIR\tasklist.exe" /FI "IMAGENAME eq ${EXE}" /FO CSV /NH'
  Pop $7
  Pop $6
  StrCpy $7 $6 16
!macroend

; The request lives in a user folder. Write it with Explorer's token.
!macro RequestQuit LEGACY
  System::Call 'user32::GetShellWindow() p.r0'
  System::Call 'user32::GetWindowThreadProcessId(p r0, *i .r1) i'
  System::Call 'kernel32::OpenProcess(i 0x1000, i 0, i r1) p.r2'
  ${If} $2 != 0
    System::Call 'advapi32::OpenProcessToken(p r2, i 0xA, *p .r3) i.r0'
    ${If} $0 != 0
      System::Call 'advapi32::GetTokenInformation(p r3, i 20, *i .r4, i 4, *i .r5) i.r0'
      ${If} $0 != 0
      ${AndIf} $4 == 0
        System::Call 'advapi32::ImpersonateLoggedOnUser(p r3) i.r0'
        ${If} $0 != 0
          ClearErrors
          ${If} ${LEGACY} == 1
            ; Older releases only understand inbox.txt.
            FileOpen $9 "$APPDATA\app.twintunnel\inbox.txt" a
            ${IfNot} ${Errors}
              FileSeek $9 0 END
              FileWrite $9 "quit$\r$\n"
              FileClose $9
            ${EndIf}
          ${Else}
            FileOpen $9 "$APPDATA\app.twintunnel\installer.quit" a
            ${IfNot} ${Errors}
              FileClose $9
            ${EndIf}
          ${EndIf}
          System::Call 'advapi32::RevertToSelf() i.r0'
          ${If} $0 == 0
            Abort
          ${EndIf}
        ${EndIf}
      ${EndIf}
      System::Call 'kernel32::CloseHandle(p r3) i'
    ${EndIf}
    System::Call 'kernel32::CloseHandle(p r2) i'
  ${EndIf}
!macroend

!macro CloseApp LEGACY
  !insertmacro AppRunning
  ${If} $7 == '"${EXE}"'
    !insertmacro RequestQuit ${LEGACY}
    StrCpy $8 0
    ${Do}
      Sleep 500
      !insertmacro AppRunning
      ${If} $7 != '"${EXE}"'
        ${Break}
      ${EndIf}
      IntOp $8 $8 + 1
      ${If} $8 >= 24
        MessageBox MB_OK|MB_ICONSTOP "Quit TwinTunnel from the tray, then run this again." /SD IDOK
        Abort
      ${EndIf}
    ${Loop}
  ${EndIf}
!macroend

!macro SchedulerPath
  StrCpy $Scheduler "$SYSDIR\schtasks.exe"
  ${If} ${FileExists} "$WINDIR\Sysnative\schtasks.exe"
    StrCpy $Scheduler "$WINDIR\Sysnative\schtasks.exe"
  ${EndIf}
!macroend

!macro DeleteTask NAME
  nsExec::Exec /TIMEOUT=5000 '"$Scheduler" /query /tn "${NAME}"'
  Pop $0
  ${If} $0 == 0
    nsExec::Exec /TIMEOUT=5000 '"$Scheduler" /delete /tn "${NAME}" /f'
    Pop $0
    ${If} $0 != 0
      MessageBox MB_OK|MB_ICONSTOP "Couldn't remove the old TwinTunnel task." /SD IDOK
      Abort
    ${EndIf}
  ${EndIf}
!macroend

; Never install through an existing junction or overwrite a linked file.
!macro CheckPath PATH
  System::Call 'kernel32::GetFileAttributesW(w "${PATH}") i.r0'
  ${If} $0 != -1
    IntOp $0 $0 & 0x400
    ${If} $0 != 0
      MessageBox MB_OK|MB_ICONSTOP "A link in the TwinTunnel folder prevents safe installation." /SD IDOK
      Abort
    ${EndIf}
  ${EndIf}
!macroend

Function StartApp
  ${If} $SetupResult == 0
  ${OrIf} $SetupResult == 2
    ClearErrors
    ExecWait '"$INSTDIR\${EXE}" --installer-start' $0
    ${IfNot} ${Errors}
    ${AndIf} $0 == 0
      Return
    ${EndIf}
  ${EndIf}
  Exec '"$WINDIR\explorer.exe" "$INSTDIR\${EXE}"'
FunctionEnd

Function .onInit
  SetRegView 64
  StrCpy $INSTDIR "$PROGRAMFILES64\${APP}"
  !insertmacro CheckPath "$PROGRAMFILES64"
  !insertmacro CheckPath "$INSTDIR"
  ReadRegStr $0 HKLM "${UNINST_KEY}" "InstallLocation"
  ${If} $0 != $INSTDIR
    FindFirst $2 $3 "$INSTDIR\*"
    ${While} $3 != ""
      ${If} $3 != "."
      ${AndIf} $3 != ".."
        FindClose $2
        MessageBox MB_OK|MB_ICONSTOP "The TwinTunnel folder is already in use. Move its files before installing." /SD IDOK
        Abort
      ${EndIf}
      FindNext $2 $3
    ${EndWhile}
    FindClose $2
  ${EndIf}
  ; The UI runs on Microsoft Edge WebView2, built into Windows 11 and most Windows 10 PCs.
  ReadRegStr $0 HKLM "SOFTWARE\WOW6432Node\Microsoft\EdgeUpdate\Clients\{F3017226-FE2A-4295-8BDF-00C3A9A7E4C5}" "pv"
  ReadRegStr $1 HKCU "Software\Microsoft\EdgeUpdate\Clients\{F3017226-FE2A-4295-8BDF-00C3A9A7E4C5}" "pv"
  ${If} $0 == ""
  ${AndIf} $1 == ""
    MessageBox MB_YESNO|MB_ICONINFORMATION "TwinTunnel needs the Microsoft Edge WebView2 Runtime, which this PC doesn't seem to have.$\n$\nOpen Microsoft's download page now? (Install it, then run this installer again.)" IDNO +2
    Exec '"$WINDIR\explorer.exe" "https://developer.microsoft.com/microsoft-edge/webview2/#download"'
    Abort
  ${EndIf}
FunctionEnd

Section "Install"
  ReadRegStr $1 HKLM "${UNINST_KEY}" "InstallLocation"
  ${If} $1 == $INSTDIR
    !insertmacro CloseApp 0
  ${Else}
    !insertmacro CloseApp 1
  ${EndIf}
  !insertmacro CheckPath "$INSTDIR\${EXE}"
  !insertmacro CheckPath "$INSTDIR\wintun.dll"
  !insertmacro CheckPath "$INSTDIR\wintun-LICENSE.txt"
  !insertmacro CheckPath "$INSTDIR\LICENSE.txt"
  !insertmacro CheckPath "$INSTDIR\THIRD-PARTY-NOTICES.txt"
  !insertmacro CheckPath "$INSTDIR\README.txt"
  !insertmacro CheckPath "$INSTDIR\uninstall.exe"
  !insertmacro CheckExtensionFiles
  SetOutPath "$INSTDIR"
  File "${EXE}"
  File "wintun.dll"
  File "wintun-LICENSE.txt"
  File "LICENSE.txt"
  File "THIRD-PARTY-NOTICES.txt"
  File "README.txt"
  !insertmacro InstallExtensionFiles
  SetOutPath "$INSTDIR"
  WriteUninstaller "$INSTDIR\uninstall.exe"

  CreateDirectory "$SMPROGRAMS\${APP}"
  CreateShortcut "$SMPROGRAMS\${APP}\${APP}.lnk" "$INSTDIR\${EXE}"
  CreateShortcut "$DESKTOP\${APP}.lnk" "$INSTDIR\${EXE}"

  WriteRegStr HKLM "${UNINST_KEY}" "DisplayName" "${APP}"
  WriteRegStr HKLM "${UNINST_KEY}" "DisplayVersion" "${VERSION}"
  WriteRegStr HKLM "${UNINST_KEY}" "Publisher" "TwinTunnel"
  WriteRegStr HKLM "${UNINST_KEY}" "DisplayIcon" "$INSTDIR\${EXE}"
  WriteRegStr HKLM "${UNINST_KEY}" "UninstallString" '"$INSTDIR\uninstall.exe"'
  WriteRegStr HKLM "${UNINST_KEY}" "InstallLocation" "$INSTDIR"
  WriteRegDWORD HKLM "${UNINST_KEY}" "NoModify" 1
  WriteRegDWORD HKLM "${UNINST_KEY}" "NoRepair" 1
  ClearErrors
  ExecWait '"$INSTDIR\${EXE}" --installer-setup' $SetupResult
  ${If} ${Errors}
    DetailPrint "Could not launch TwinTunnel --installer-setup."
    StrCpy $SetupResult 1
  ${ElseIf} $SetupResult != 0
    DetailPrint "TwinTunnel --installer-setup exited with code $SetupResult. See TwinTunnel events in the Windows Application log."
  ${EndIf}
  ${If} $SetupResult != 0
    MessageBox MB_OK|MB_ICONSTOP "TwinTunnel setup couldn't finish. Run setup again." /SD IDOK
    SetErrorLevel 1
  ${EndIf}
SectionEnd

Function un.onInit
  SetRegView 64
  StrCpy $INSTDIR "$PROGRAMFILES64\${APP}"
  !insertmacro SchedulerPath
FunctionEnd

Section "Uninstall"
  !insertmacro CheckPath "$PROGRAMFILES64"
  !insertmacro CheckPath "$INSTDIR"
  !insertmacro CloseApp 0
  !insertmacro DeleteTask "TwinTunnel"
  !insertmacro DeleteTask "TwinTunnel at sign-in"
  !insertmacro CheckExtensionFiles
  Delete "$INSTDIR\${EXE}"
  Delete "$INSTDIR\wintun.dll"
  Delete "$INSTDIR\wintun-LICENSE.txt"
  Delete "$INSTDIR\LICENSE.txt"
  Delete "$INSTDIR\THIRD-PARTY-NOTICES.txt"
  Delete "$INSTDIR\README.txt"
  Delete "$INSTDIR\uninstall.exe"
  !insertmacro RemoveExtensionFiles
  RMDir "$INSTDIR"
  Delete "$SMPROGRAMS\${APP}\${APP}.lnk"
  RMDir "$SMPROGRAMS\${APP}"
  Delete "$DESKTOP\${APP}.lnk"
  DeleteRegKey HKLM "${UNINST_KEY}"
  DeleteRegKey HKCU "Software\${APP}\Capabilities"
  ReadRegStr $0 HKCU "Software\Microsoft\Windows\CurrentVersion\Run" "TwinTunnel"
  StrCmp $0 '"$INSTDIR\${EXE}" --tray' 0 +2
    DeleteRegValue HKCU "Software\Microsoft\Windows\CurrentVersion\Run" "TwinTunnel"
  ReadRegStr $0 HKCU "Software\Classes\twintunnel\shell\open\command" ""
  StrCmp $0 '"$INSTDIR\${EXE}" "%1"' 0 +2
    DeleteRegKey HKCU "Software\Classes\twintunnel"
  ; magnet links and .torrent files: hand them back only if they still point at TwinTunnel
  ReadRegStr $0 HKCU "Software\Classes\TwinTunnel.Torrent\shell\open\command" ""
  ${If} $0 == '"$INSTDIR\${EXE}" "%1"'
    DeleteRegKey HKCU "Software\Classes\TwinTunnel.Torrent"
    DeleteRegValue HKCU "Software\Classes\.torrent\OpenWithProgids" "TwinTunnel.Torrent"
    ReadRegStr $1 HKCU "Software\Classes\.torrent" ""
    StrCmp $1 "TwinTunnel.Torrent" 0 +2
      DeleteRegValue HKCU "Software\Classes\.torrent" ""
  ${EndIf}
  ReadRegStr $0 HKCU "Software\Classes\TwinTunnel.Magnet\shell\open\command" ""
  StrCmp $0 '"$INSTDIR\${EXE}" "%1"' 0 +2
    DeleteRegKey HKCU "Software\Classes\TwinTunnel.Magnet"
  DeleteRegValue HKCU "Software\RegisteredApplications" "TwinTunnel"
  ReadRegStr $0 HKCU "Software\Classes\magnet\shell\open\command" ""
  StrCmp $0 '"$INSTDIR\${EXE}" "%1"' 0 +2
    DeleteRegKey HKCU "Software\Classes\magnet"
  System::Call 'shell32::SHChangeNotify(i 0x08000000, i 0, p 0, p 0)'
  ; Settings and tunnel keys in %APPDATA%\app.twintunnel are kept, so reinstalling keeps your networks.
SectionEnd
