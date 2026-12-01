; Installeur Windows d'inspecto (NSIS 3, Modern UI 2).
; Installation pour le compte courant, sans droits administrateur :
; %LOCALAPPDATA%\Programs\inspecto, raccourci dans le menu Démarrer, désinstallation
; dans Paramètres > Applications.
;
; Appelé par build_windows.command (Mac) et build_windows.bat (PC) avec :
;   /DVERSION=X.Y.Z  /DSRC=<dossier des fichiers à installer>  /DOUTFILE=<installeur>  /DICON=<.ico>

Unicode true
!include "MUI2.nsh"

!ifndef VERSION | SRC | OUTFILE | ICON
  !error "VERSION, SRC, OUTFILE and ICON must be defined (see build_windows.command)."
!endif

!define APPNAME "inspecto"
!define PUBLISHER "just edit"
!define UNINST_KEY "Software\Microsoft\Windows\CurrentVersion\Uninstall\${APPNAME}"

Name "${APPNAME} ${VERSION}"
OutFile "${OUTFILE}"
InstallDir "$LOCALAPPDATA\Programs\${APPNAME}"
InstallDirRegKey HKCU "${UNINST_KEY}" "InstallLocation"
RequestExecutionLevel user
SetCompressor /SOLID lzma
ManifestDPIAware true

VIProductVersion "${VERSION}.0"
VIAddVersionKey "ProductName" "${APPNAME}"
VIAddVersionKey "ProductVersion" "${VERSION}"
VIAddVersionKey "FileVersion" "${VERSION}"
VIAddVersionKey "FileDescription" "${APPNAME} installer"
VIAddVersionKey "CompanyName" "${PUBLISHER}"
VIAddVersionKey "LegalCopyright" "MIT licence"

!define MUI_ICON "${ICON}"
!define MUI_UNICON "${ICON}"
!define MUI_ABORTWARNING
!define MUI_FINISHPAGE_RUN "$INSTDIR\inspecto.exe"

!insertmacro MUI_PAGE_DIRECTORY
!insertmacro MUI_PAGE_INSTFILES
!insertmacro MUI_PAGE_FINISH
!insertmacro MUI_UNPAGE_CONFIRM
!insertmacro MUI_UNPAGE_INSTFILES

; Langue de l'installeur : celle de Windows (français, sinon anglais).
!insertmacro MUI_LANGUAGE "English"
!insertmacro MUI_LANGUAGE "French"

Section "inspecto"
  SetShellVarContext current
  SetOutPath "$INSTDIR"
  ; Une mise à jour remplace les fichiers en place.
  File "${SRC}\inspecto.exe"
  File "${SRC}\inspecto-cli.exe"
  File "${SRC}\ffmpeg.exe"
  File "${SRC}\ffprobe.exe"
  File "${SRC}\THIRD_PARTY_NOTICES.md"
  File /nonfatal "${SRC}\FFMPEG_LICENSE.txt"

  CreateShortcut "$SMPROGRAMS\${APPNAME}.lnk" "$INSTDIR\inspecto.exe"
  WriteUninstaller "$INSTDIR\uninstall.exe"

  WriteRegStr HKCU "${UNINST_KEY}" "DisplayName" "${APPNAME}"
  WriteRegStr HKCU "${UNINST_KEY}" "DisplayVersion" "${VERSION}"
  WriteRegStr HKCU "${UNINST_KEY}" "Publisher" "${PUBLISHER}"
  WriteRegStr HKCU "${UNINST_KEY}" "DisplayIcon" "$INSTDIR\inspecto.exe"
  WriteRegStr HKCU "${UNINST_KEY}" "InstallLocation" "$INSTDIR"
  WriteRegStr HKCU "${UNINST_KEY}" "URLInfoAbout" "https://github.com/noar-justedit/inspecto"
  WriteRegStr HKCU "${UNINST_KEY}" "UninstallString" '"$INSTDIR\uninstall.exe"'
  WriteRegStr HKCU "${UNINST_KEY}" "QuietUninstallString" '"$INSTDIR\uninstall.exe" /S'
  WriteRegDWORD HKCU "${UNINST_KEY}" "NoModify" 1
  WriteRegDWORD HKCU "${UNINST_KEY}" "NoRepair" 1
SectionEnd

Section "Uninstall"
  SetShellVarContext current
  Delete "$SMPROGRAMS\${APPNAME}.lnk"
  ; Seuls les fichiers installés sont supprimés, jamais le dossier entier : rien d'autre que
  ; l'utilisateur y aurait mis n'est touché.
  Delete "$INSTDIR\inspecto.exe"
  Delete "$INSTDIR\inspecto-cli.exe"
  Delete "$INSTDIR\ffmpeg.exe"
  Delete "$INSTDIR\ffprobe.exe"
  Delete "$INSTDIR\THIRD_PARTY_NOTICES.md"
  Delete "$INSTDIR\FFMPEG_LICENSE.txt"
  Delete "$INSTDIR\uninstall.exe"
  RMDir "$INSTDIR"
  DeleteRegKey HKCU "${UNINST_KEY}"
SectionEnd
