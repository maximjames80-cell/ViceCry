; ViceCry per-user source installer (NSIS 3.x / MUI2)
; Builds ViceCrySetup.exe from a staged SOURCE payload:
;   /DVERSION=x.y.z /DPAYLOAD=<staged-source-dir> /DICON=<icon.ico> /DOUTFILE=<ViceCrySetup.exe>
;
; Unlike the release installer (vicecry-setup.nsi, used by build-release.ps1
; for ready-built binaries), this variant ships the source tree and lets
; scripts\setup-helper.ps1 build vicecry.exe and vicecry-launcher.exe on the
; player's PC the first time (Rust 1.98.1 required; the helper checks and
; explains). Installs into %LOCALAPPDATA%\ViceCry, no admin needed.

Unicode True

!include "MUI2.nsh"

!ifndef VERSION
  !error "VERSION must be defined (/DVERSION=x.y.z)"
!endif
!ifndef PAYLOAD
  !error "PAYLOAD must be defined (/DPAYLOAD=path)"
!endif
!ifndef ICON
  !error "ICON must be defined (/DICON=path)"
!endif
!ifndef OUTFILE
  !error "OUTFILE must be defined (/DOUTFILE=path)"
!endif

!define APP_NAME "ViceCry"
!define PUBLISHER "VortexAI"
!define UNINSTALL_KEY "Software\Microsoft\Windows\CurrentVersion\Uninstall\${APP_NAME}"
!define APP_KEY "Software\${APP_NAME}"

Name "${APP_NAME} ${VERSION} (Setup)"
OutFile "${OUTFILE}"
InstallDir "$LOCALAPPDATA\${APP_NAME}"
InstallDirRegKey HKCU "${APP_KEY}" "InstallDir"
RequestExecutionLevel user
SetCompressor /SOLID lzma
ShowInstDetails show
ShowUnInstDetails show

; Modern UI configuration
!define MUI_ABORTWARNING
!define MUI_ICON "${ICON}"
!define MUI_UNICON "${ICON}"
!define MUI_WELCOMEPAGE_TITLE "Install ${APP_NAME} ${VERSION}"
!define MUI_WELCOMEPAGE_TEXT "This wizard installs the ${APP_NAME} source into your user folder and then builds the runtime and launcher on your PC (Rust required; one console window shows the build).$\r$\n$\r$\nNo administrator rights are needed. Keep the box on the last page checked so the setup runs."
!define MUI_FINISHPAGE_RUN "$INSTDIR\setup-helper.cmd"
!define MUI_FINISHPAGE_RUN_TEXT "Build ${APP_NAME} now and install the launcher"
!define MUI_FINISHPAGE_NOAUTOCLOSE

!insertmacro MUI_PAGE_WELCOME
!insertmacro MUI_PAGE_DIRECTORY
!insertmacro MUI_PAGE_INSTFILES
!insertmacro MUI_PAGE_FINISH

!insertmacro MUI_UNPAGE_CONFIRM
!insertmacro MUI_UNPAGE_INSTFILES
!insertmacro MUI_UNPAGE_FINISH

!insertmacro MUI_LANGUAGE "English"

Section "Install" SecInstall
  SetOutPath "$INSTDIR"

  ; The staged source tree. Never delete anything here first: an upgrade
  ; keeps runtimes, mods, saves, caches and the launcher config in place.
  File /r "${PAYLOAD}\*.*"

  ; Save install dir for future upgrades
  WriteRegStr HKCU "${APP_KEY}" "InstallDir" "$INSTDIR"

  WriteUninstaller "$INSTDIR\Uninstall.exe"

  SectionGetSize ${SecInstall} $0

  WriteRegStr HKCU "${UNINSTALL_KEY}" "DisplayName" "${APP_NAME} ${VERSION}"
  WriteRegStr HKCU "${UNINSTALL_KEY}" "DisplayVersion" "${VERSION}"
  WriteRegStr HKCU "${UNINSTALL_KEY}" "Publisher" "${PUBLISHER}"
  WriteRegStr HKCU "${UNINSTALL_KEY}" "DisplayIcon" "$INSTDIR\setup-helper.cmd,0"
  WriteRegStr HKCU "${UNINSTALL_KEY}" "InstallLocation" "$INSTDIR"
  WriteRegStr HKCU "${UNINSTALL_KEY}" "UninstallString" '"$INSTDIR\Uninstall.exe"'
  WriteRegStr HKCU "${UNINSTALL_KEY}" "QuietUninstallString" '"$INSTDIR\Uninstall.exe" /S'
  WriteRegDWORD HKCU "${UNINSTALL_KEY}" "NoModify" 1
  WriteRegDWORD HKCU "${UNINSTALL_KEY}" "NoRepair" 1
  WriteRegDWORD HKCU "${UNINSTALL_KEY}" "EstimatedSize" $0

  ; One shortcut so the setup is reachable without the Finish page; the
  ; helper adds the real game shortcuts after the build.
  CreateDirectory "$SMPROGRAMS\${APP_NAME}"
  CreateShortCut "$SMPROGRAMS\${APP_NAME}\Finish ${APP_NAME} setup.lnk" "$INSTDIR\setup-helper.cmd" "" "" 0
SectionEnd

Section "Uninstall"
  ; Remove the Finish-setup shortcut only; the helper's shortcuts may point
  ; at executables the player built, so they are removed explicitly below.
  Delete "$SMPROGRAMS\${APP_NAME}\Finish ${APP_NAME} setup.lnk"
  Delete "$DESKTOP\ViceCry.lnk"
  Delete "$DESKTOP\Finish ViceCry setup.lnk"
  Delete "$SMPROGRAMS\${APP_NAME}\ViceCry.lnk"
  Delete "$SMPROGRAMS\${APP_NAME}\Uninstall ViceCry.lnk"
  RMDir "$SMPROGRAMS\${APP_NAME}"

  ; Remove the source tree and build output, keep everything the player or
  ; the launcher owns (runtimes, mods, saves, caches, logs, config).
  RMDir /r "$INSTDIR\target"
  RMDir /r "$INSTDIR\apps"
  RMDir /r "$INSTDIR\crates"
  RMDir /r "$INSTDIR\docs"
  RMDir /r "$INSTDIR\linux"
  RMDir /r "$INSTDIR\scripts"
  RMDir /r "$INSTDIR\shaders"
  RMDir /r "$INSTDIR\third-party"
  RMDir /r "$INSTDIR\.cargo"
  Delete "$INSTDIR\.gitignore"
  Delete "$INSTDIR\.vicecry-root"
  Delete "$INSTDIR\rust-toolchain.toml"
  Delete "$INSTDIR\rustfmt.toml"
  Delete "$INSTDIR\Cargo.lock"
  Delete "$INSTDIR\Cargo.toml"
  Delete "$INSTDIR\LICENSE"
  Delete "$INSTDIR\README.md"
  Delete "$INSTDIR\CHANGELOG.md"
  Delete "$INSTDIR\setup-helper.ps1"
  Delete "$INSTDIR\setup-helper.cmd"
  Delete "$INSTDIR\Uninstall.exe"
  RMDir "$INSTDIR"

  ; Clean registry entries
  DeleteRegKey HKCU "${UNINSTALL_KEY}"
  DeleteRegKey HKCU "${APP_KEY}"
SectionEnd
