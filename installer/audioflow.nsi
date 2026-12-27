; AudioFlow installer: per user, without administrator rights.
;
;   makensis /DVERSION=0.2.0 /DSTAGE=<folder with the program> /DOUTFILE=<setup.exe> audioflow.nsi
;
; Command line of the result:
;   /S          silent
;   /D=<path>   install there (must be the last one)
;   /TEST=<dir> for test-install.ps1: shortcuts, settings and registry entries
;               go to a separate place, so that a real AudioFlow is not touched
; Command line of uninstall.exe:
;   /S          silent; settings and sounds are kept
;   /PURGE      delete the settings and the sounds too
;
; It never installs drivers, never starts with Windows on its own (there is an
; option in AudioFlow) and never deletes recordings.

Unicode true
!include MUI2.nsh
!include LogicLib.nsh
!include FileFunc.nsh
!include x64.nsh
!include WinVer.nsh

!ifndef VERSION
  !error "Falta /DVERSION"
!endif
!ifndef STAGE
  !error "Falta /DSTAGE"
!endif
!ifndef OUTFILE
  !error "Falta /DOUTFILE"
!endif
; "1.2.3-rc.1" -> "1.2.3"
!searchparse "${VERSION}-" "" NUMBERS "-"

Name "AudioFlow"
OutFile "${OUTFILE}"
InstallDir "$LOCALAPPDATA\Programs\AudioFlow"
RequestExecutionLevel user
SetCompressor /SOLID lzma
; The same files give the same installer.
SetDateSave off
ManifestDPIAware true
BrandingText "AudioFlow ${VERSION}"

VIProductVersion "${NUMBERS}.0"
VIAddVersionKey "ProductName" "AudioFlow"
VIAddVersionKey "ProductVersion" "${VERSION}"
VIAddVersionKey "FileVersion" "${VERSION}"
VIAddVersionKey "FileDescription" "AudioFlow setup"
VIAddVersionKey "LegalCopyright" "AudioFlow contributors"

Var TestRoot
Var Roaming
Var Local
Var Programs
Var Desk
Var UninstallKey
Var RunKey

!define MUI_ABORTWARNING
!define MUI_FINISHPAGE_RUN "$INSTDIR\audioflow.exe"
!insertmacro MUI_PAGE_WELCOME
!insertmacro MUI_PAGE_COMPONENTS
!insertmacro MUI_PAGE_DIRECTORY
!insertmacro MUI_PAGE_INSTFILES
!insertmacro MUI_PAGE_FINISH
!insertmacro MUI_UNPAGE_COMPONENTS
!insertmacro MUI_UNPAGE_INSTFILES
; The language of Windows is chosen on its own; the first one is the fallback.
!insertmacro MUI_LANGUAGE "English"
!insertmacro MUI_LANGUAGE "Spanish"

LangString SecDesktop ${LANG_ENGLISH} "Desktop shortcut"
LangString SecDesktop ${LANG_SPANISH} "Acceso directo en el escritorio"
LangString SecData ${LANG_ENGLISH} "Delete my settings and sounds"
LangString SecData ${LANG_SPANISH} "Borrar mis ajustes y sonidos"
LangString DescApp ${LANG_ENGLISH} "The program and its Start menu entry."
LangString DescApp ${LANG_SPANISH} "El programa y su entrada en el menú Inicio."
LangString DescData ${LANG_ENGLISH} "Profiles, settings, history and the sounds added to the soundboard. Recordings are never deleted."
LangString DescData ${LANG_SPANISH} "Perfiles, ajustes, registros y los sonidos añadidos al soundboard. Las grabaciones no se borran nunca."
LangString StillRunning ${LANG_ENGLISH} "AudioFlow is still running.$\r$\n$\r$\nClose it from the icon next to the clock (right click, Quit completely) and try again."
LangString StillRunning ${LANG_SPANISH} "AudioFlow sigue abierto.$\r$\n$\r$\nCiérralo desde el icono junto al reloj (clic derecho, Salir completamente) y vuelve a intentarlo."
LangString InUse ${LANG_ENGLISH} "The program cannot be replaced: something is using it.$\r$\n$INSTDIR\audioflow.exe"
LangString InUse ${LANG_SPANISH} "No se puede reemplazar el programa: algo lo está usando.$\r$\n$INSTDIR\audioflow.exe"
LangString NeedsWindows ${LANG_ENGLISH} "AudioFlow needs 64-bit Windows 10 or later."
LangString NeedsWindows ${LANG_SPANISH} "AudioFlow necesita Windows 10 de 64 bits o posterior."

!macro Places UN
Function ${UN}Places
  ClearErrors
  ${GetParameters} $0
  ${GetOptions} $0 "/TEST=" $TestRoot
  ${If} ${Errors}
    StrCpy $TestRoot ""
    StrCpy $Roaming "$APPDATA"
    StrCpy $Local "$LOCALAPPDATA"
    StrCpy $Programs "$SMPROGRAMS"
    StrCpy $Desk "$DESKTOP"
    StrCpy $UninstallKey "Software\Microsoft\Windows\CurrentVersion\Uninstall\AudioFlow"
    StrCpy $RunKey "Software\Microsoft\Windows\CurrentVersion\Run"
  ${Else}
    StrCpy $Roaming "$TestRoot\roaming"
    StrCpy $Local "$TestRoot\local"
    StrCpy $Programs "$TestRoot\menu"
    StrCpy $Desk "$TestRoot\desktop"
    StrCpy $UninstallKey "Software\AudioFlow-test\Uninstall"
    StrCpy $RunKey "Software\AudioFlow-test\Run"
  ${EndIf}
  ClearErrors
FunctionEnd
!macroend
!insertmacro Places ""
!insertmacro Places "un."

; Asks the AudioFlow that is running to save and close.
!macro CloseApp PROGRAM
  ${If} $TestRoot == ""
    ${Do}
      ExecWait '"${PROGRAM}" --quit' $0
      ${If} $0 = 0
        ${ExitDo}
      ${EndIf}
      MessageBox MB_RETRYCANCEL|MB_ICONEXCLAMATION "$(StillRunning)" /SD IDCANCEL IDRETRY +3
        SetErrorLevel 3
        Quit
    ${Loop}
  ${EndIf}
!macroend

Function .onInit
  ${IfNot} ${RunningX64}
  ${OrIfNot} ${AtLeastWin10}
    MessageBox MB_OK|MB_ICONSTOP "$(NeedsWindows)" /SD IDOK
    SetErrorLevel 4
    Quit
  ${EndIf}
  Call Places
  ; An update goes where AudioFlow already is, unless /D says otherwise.
  ReadRegStr $0 HKCU "$UninstallKey" "InstallLocation"
  ${If} $0 != ""
  ${AndIf} $INSTDIR == "$LOCALAPPDATA\Programs\AudioFlow"
    StrCpy $INSTDIR $0
  ${EndIf}
FunctionEnd

Section "AudioFlow" SEC_APP
  SectionIn RO
  InitPluginsDir
  SetOutPath "$PLUGINSDIR"
  File "${STAGE}\audioflow.exe"
  !insertmacro CloseApp "$PLUGINSDIR\audioflow.exe"

  SetOutPath "$INSTDIR"
  ; An antivirus may hold the old program for a moment after it closes.
  StrCpy $1 0
  ${Do}
    ClearErrors
    CopyFiles /SILENT "$PLUGINSDIR\audioflow.exe" "$INSTDIR\audioflow.exe"
    ${IfNot} ${Errors}
      ${ExitDo}
    ${EndIf}
    IntOp $1 $1 + 1
    ${If} $1 >= 20
      MessageBox MB_OK|MB_ICONSTOP "$(InUse)" /SD IDOK
      SetErrorLevel 5
      Quit
    ${EndIf}
    Sleep 500
  ${Loop}

  RMDir /r "$INSTDIR\docs"
  SetOutPath "$INSTDIR\docs"
  File /x "audioflow.exe" /x "portable.txt" "${STAGE}\*.*"
  SetOutPath "$INSTDIR"
  ; Left by the script that installed the first private versions.
  Delete "$INSTDIR\uninstall.ps1"
  Delete "$INSTDIR\README.md"
  Delete "$INSTDIR\ROADMAP.md"

  CreateDirectory "$Programs"
  CreateShortcut "$Programs\AudioFlow.lnk" "$INSTDIR\audioflow.exe"

  WriteUninstaller "$INSTDIR\uninstall.exe"
  WriteRegStr HKCU "$UninstallKey" "DisplayName" "AudioFlow"
  WriteRegStr HKCU "$UninstallKey" "DisplayVersion" "${VERSION}"
  WriteRegStr HKCU "$UninstallKey" "Publisher" "AudioFlow"
  WriteRegStr HKCU "$UninstallKey" "InstallLocation" "$INSTDIR"
  WriteRegStr HKCU "$UninstallKey" "DisplayIcon" "$INSTDIR\audioflow.exe,0"
  WriteRegStr HKCU "$UninstallKey" "UninstallString" '"$INSTDIR\uninstall.exe"'
  WriteRegStr HKCU "$UninstallKey" "QuietUninstallString" '"$INSTDIR\uninstall.exe" /S'
  WriteRegDWORD HKCU "$UninstallKey" "NoModify" 1
  WriteRegDWORD HKCU "$UninstallKey" "NoRepair" 1
  ${GetSize} "$INSTDIR" "/S=0K" $0 $1 $2
  WriteRegDWORD HKCU "$UninstallKey" "EstimatedSize" $0
SectionEnd

Section /o "$(SecDesktop)" SEC_DESKTOP
  CreateDirectory "$Desk"
  CreateShortcut "$Desk\AudioFlow.lnk" "$INSTDIR\audioflow.exe"
SectionEnd

!insertmacro MUI_FUNCTION_DESCRIPTION_BEGIN
  !insertmacro MUI_DESCRIPTION_TEXT ${SEC_APP} "$(DescApp)"
!insertmacro MUI_FUNCTION_DESCRIPTION_END

Section "un.AudioFlow" UNSEC_APP
  SectionIn RO
  ${If} ${FileExists} "$INSTDIR\audioflow.exe"
    !insertmacro CloseApp "$INSTDIR\audioflow.exe"
  ${EndIf}
  ; Only what was installed: the folder may hold files of the user.
  Delete /REBOOTOK "$INSTDIR\audioflow.exe"
  RMDir /r "$INSTDIR\docs"
  Delete "$INSTDIR\uninstall.exe"
  RMDir "$INSTDIR"
  Delete "$Programs\AudioFlow.lnk"
  Delete "$Desk\AudioFlow.lnk"
  DeleteRegKey HKCU "$UninstallKey"
  ReadRegStr $0 HKCU "$RunKey" "AudioFlow"
  ${If} $0 == '"$INSTDIR\audioflow.exe" --minimized'
    DeleteRegValue HKCU "$RunKey" "AudioFlow"
  ${EndIf}
SectionEnd

Section /o "un.$(SecData)" UNSEC_DATA
  RMDir /r "$Roaming\AudioFlow\AudioFlow"
  RMDir /r "$Roaming\AudioFlow\data"
  RMDir "$Roaming\AudioFlow"
  RMDir /r "$Local\AudioFlow\AudioFlow"
  RMDir "$Local\AudioFlow"
SectionEnd

!insertmacro MUI_UNFUNCTION_DESCRIPTION_BEGIN
  !insertmacro MUI_DESCRIPTION_TEXT ${UNSEC_APP} "$(DescApp)"
  !insertmacro MUI_DESCRIPTION_TEXT ${UNSEC_DATA} "$(DescData)"
!insertmacro MUI_UNFUNCTION_DESCRIPTION_END

Function un.onInit
  Call un.Places
  ${GetParameters} $0
  ClearErrors
  ${GetOptions} $0 "/PURGE" $1
  ${IfNot} ${Errors}
    SectionSetFlags ${UNSEC_DATA} ${SF_SELECTED}
  ${EndIf}
  ClearErrors
FunctionEnd
