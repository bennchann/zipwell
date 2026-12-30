; makensis -DVERSION=1.0.0 -DEXE=path\to\zipwell.exe -DOUT=Zipwell-Setup.exe zipwell.nsi
Unicode true
!include MUI2.nsh
!include FileFunc.nsh
!define CLASSES "Software\Classes"
!define UNINSTALL "Software\Microsoft\Windows\CurrentVersion\Uninstall\Zipwell"

Name "Zipwell"
OutFile "${OUT}"
InstallDir "$LOCALAPPDATA\Programs\Zipwell"
RequestExecutionLevel user
SetCompressor /SOLID lzma
ManifestDPIAware true
VIProductVersion "${VERSION}.0"
VIAddVersionKey ProductName "Zipwell"
VIAddVersionKey FileDescription "Zipwell setup"
VIAddVersionKey FileVersion "${VERSION}"
VIAddVersionKey ProductVersion "${VERSION}"
VIAddVersionKey LegalCopyright ""

!define MUI_ICON "..\assets\icon.ico"
!define MUI_UNICON "..\assets\icon.ico"
!define MUI_FINISHPAGE_TITLE "Zipwell is installed"
!define MUI_FINISHPAGE_TEXT "To open archives with a double-click, choose Zipwell for .zip, .rar and the others on the Windows page that opens next."
!define MUI_FINISHPAGE_RUN
!define MUI_FINISHPAGE_RUN_TEXT "Choose Zipwell as my default"
!define MUI_FINISHPAGE_RUN_FUNCTION Defaults
!insertmacro MUI_PAGE_INSTFILES
!insertmacro MUI_PAGE_FINISH
!insertmacro MUI_UNPAGE_CONFIRM
!insertmacro MUI_UNPAGE_INSTFILES
!insertmacro MUI_LANGUAGE "English"

!macro EachEnding Do
  !insertmacro ${Do} zip
  !insertmacro ${Do} rar
  !insertmacro ${Do} 7z
  !insertmacro ${Do} tar
  !insertmacro ${Do} gz
  !insertmacro ${Do} tgz
  !insertmacro ${Do} bz2
  !insertmacro ${Do} tbz2
  !insertmacro ${Do} xz
  !insertmacro ${Do} txz
  !insertmacro ${Do} zst
!macroend

; Offer Zipwell for this ending, and add the right-click items whatever the default is.
!macro Add ext
  WriteRegStr HKCU "${CLASSES}\.${ext}\OpenWithProgids" "Zipwell.Archive" ""
  WriteRegStr HKCU "Software\Zipwell\Capabilities\FileAssociations" ".${ext}" "Zipwell.Archive"
  WriteRegStr HKCU "${CLASSES}\SystemFileAssociations\.${ext}\shell\Zipwell.Extract" "" "Extract with Zipwell"
  WriteRegStr HKCU "${CLASSES}\SystemFileAssociations\.${ext}\shell\Zipwell.Extract" "Icon" "$INSTDIR\Zipwell.exe"
  WriteRegStr HKCU "${CLASSES}\SystemFileAssociations\.${ext}\shell\Zipwell.Extract\command" "" '"$INSTDIR\Zipwell.exe" --extract "%1"'
  WriteRegStr HKCU "${CLASSES}\SystemFileAssociations\.${ext}\shell\Zipwell.Look" "" "Look inside with Zipwell"
  WriteRegStr HKCU "${CLASSES}\SystemFileAssociations\.${ext}\shell\Zipwell.Look" "Icon" "$INSTDIR\Zipwell.exe"
  WriteRegStr HKCU "${CLASSES}\SystemFileAssociations\.${ext}\shell\Zipwell.Look\command" "" '"$INSTDIR\Zipwell.exe" --look "%1"'
!macroend
!macro Remove ext
  DeleteRegValue HKCU "${CLASSES}\.${ext}\OpenWithProgids" "Zipwell.Archive"
  DeleteRegKey HKCU "${CLASSES}\SystemFileAssociations\.${ext}\shell\Zipwell.Extract"
  DeleteRegKey HKCU "${CLASSES}\SystemFileAssociations\.${ext}\shell\Zipwell.Look"
!macroend

Function Defaults
  ExecShell "open" "ms-settings:defaultapps?registeredAppUser=Zipwell"
FunctionEnd

Section
  SetOutPath "$INSTDIR"
  ; A running copy keeps its file locked, but Windows lets it be renamed.
  Delete "$INSTDIR\Zipwell.old*"
  ClearErrors
  File /oname=Zipwell.new "${EXE}"
  IfErrors failed
  GetTempFileName $0 "$INSTDIR"
  Delete $0
  ${GetFileName} $0 $0
  Rename "$INSTDIR\Zipwell.exe" "$INSTDIR\Zipwell.old$0"
  ClearErrors
  Rename "$INSTDIR\Zipwell.new" "$INSTDIR\Zipwell.exe"
  IfErrors 0 copied
  Rename "$INSTDIR\Zipwell.old$0" "$INSTDIR\Zipwell.exe"
failed:
  SetErrorLevel 2
  Abort "Zipwell couldn't be saved. Close it and try again."
copied:
  File "licenses.txt"
  Delete "$INSTDIR\Zipwell.old*"
  CreateShortcut "$SMPROGRAMS\Zipwell.lnk" "$INSTDIR\Zipwell.exe"

  WriteRegStr HKCU "${CLASSES}\Zipwell.Archive" "" "Archive"
  WriteRegStr HKCU "${CLASSES}\Zipwell.Archive\DefaultIcon" "" "$INSTDIR\Zipwell.exe,0"
  WriteRegStr HKCU "${CLASSES}\Zipwell.Archive\shell\open\command" "" '"$INSTDIR\Zipwell.exe" "%1"'
  WriteRegStr HKCU "Software\Zipwell\Capabilities" "ApplicationName" "Zipwell"
  WriteRegStr HKCU "Software\Zipwell\Capabilities" "ApplicationDescription" "Opens zip, RAR, 7z and other archives"
  WriteRegStr HKCU "Software\RegisteredApplications" "Zipwell" "Software\Zipwell\Capabilities"
  !insertmacro EachEnding Add

  WriteUninstaller "$INSTDIR\Uninstall.exe"
  WriteRegStr HKCU "${UNINSTALL}" "DisplayName" "Zipwell"
  WriteRegStr HKCU "${UNINSTALL}" "DisplayVersion" "${VERSION}"
  WriteRegStr HKCU "${UNINSTALL}" "DisplayIcon" "$INSTDIR\Zipwell.exe"
  WriteRegStr HKCU "${UNINSTALL}" "UninstallString" '"$INSTDIR\Uninstall.exe"'
  WriteRegStr HKCU "${UNINSTALL}" "QuietUninstallString" '"$INSTDIR\Uninstall.exe" /S'
  WriteRegDWORD HKCU "${UNINSTALL}" "NoModify" 1
  WriteRegDWORD HKCU "${UNINSTALL}" "NoRepair" 1
  ${RefreshShellIcons}
SectionEnd

Section Uninstall
  ; It can be waiting in the background to install an update.
  nsExec::Exec 'taskkill /F /IM Zipwell.exe'
  Sleep 500
  Delete "$INSTDIR\Zipwell.exe"
  Delete "$INSTDIR\Zipwell.old*"
  Delete "$INSTDIR\licenses.txt"
  Delete "$INSTDIR\Uninstall.exe"
  RMDir "$INSTDIR"
  Delete "$SMPROGRAMS\Zipwell.lnk"
  Delete "$APPDATA\Zipwell\settings.json"
  Delete "$APPDATA\Zipwell\running.lock"
  Delete "$APPDATA\Zipwell\update.lock"
  Delete "$APPDATA\Zipwell\last-check"
  Delete "$APPDATA\Zipwell\update-error.txt"
  RMDir /r "$APPDATA\Zipwell\update"
  RMDir "$APPDATA\Zipwell\inbox"
  RMDir "$APPDATA\Zipwell"
  !insertmacro EachEnding Remove
  DeleteRegKey HKCU "${CLASSES}\Zipwell.Archive"
  DeleteRegKey HKCU "Software\Zipwell"
  DeleteRegValue HKCU "Software\RegisteredApplications" "Zipwell"
  DeleteRegKey HKCU "${UNINSTALL}"
  ${RefreshShellIcons}
SectionEnd
