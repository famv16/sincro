; Instalador NSIS para Sincro (Windows x64)
; Uso recomendado:  build\package_windows.ps1   (o build\run_windows_package.bat)
; Manual:           cd build && makensis installer_windows.nsi
; Requiere NSIS 3.x y el binario en target\release\sincro.exe.

Unicode true

!define APP_NAME "Sincro"
!define APP_VERSION "1.0.0"
!define APP_PUBLISHER "Sincro"
!define EXE "sincro.exe"

Name "${APP_NAME} ${APP_VERSION}"
OutFile "..\dist\${APP_NAME}-${APP_VERSION}-windows-x64-setup.exe"

; Instalacion por usuario (sin UAC / administrador): doble clic y listo.
InstallDir "$LOCALAPPDATA\Programs\${APP_NAME}"
InstallDirRegKey HKCU "Software\${APP_NAME}" "InstallDir"
RequestExecutionLevel user
ShowInstDetails show
ShowUninstDetails show

!include "MUI2.nsh"
!define MUI_ABORTWARNING
!define MUI_ICON "..\assets\icon.ico"
!define MUI_UNICON "..\assets\icon.ico"
!define MUI_WELCOMEPAGE_TITLE "Instalar Sincro"
!define MUI_WELCOMEPAGE_TEXT "Sincro alinea subtitulos SRT con audio usando Whisper.$\r$\n$\r$\nSe instala para tu usuario (no hace falta administrador). La instalacion es liviana: los modelos de Whisper se descargan solos la primera vez que los usas, y solo el que elijas."
!insertmacro MUI_PAGE_WELCOME
!insertmacro MUI_PAGE_DIRECTORY
!insertmacro MUI_PAGE_INSTFILES
!define MUI_FINISHPAGE_RUN "$INSTDIR\${EXE}"
!define MUI_FINISHPAGE_RUN_TEXT "Abrir Sincro ahora"
!define MUI_FINISHPAGE_TITLE "Sincro quedo instalado"
!define MUI_FINISHPAGE_TEXT "Ya podes abrir Sincro desde el menu Inicio o el escritorio. La primera vez que transcribas o alinees, Sincro descarga el modelo de Whisper que elijas (con aviso en notificaciones)."
!insertmacro MUI_PAGE_FINISH
!insertmacro MUI_UNPAGE_CONFIRM
!insertmacro MUI_UNPAGE_INSTFILES
!insertmacro MUI_LANGUAGE "Spanish"
!insertmacro MUI_LANGUAGE "English"

Section "Sincro" SecMain
  SetShellVarContext current
  SetOutPath "$INSTDIR"
  File "..\target\release\${EXE}"
  File "..\assets\icon.ico"
  File "..\assets\icon.svg"
  File "..\assets\icons\256.png"
  File "..\assets\icons\128.png"
  File "..\assets\icons\64.png"
  File "..\assets\icons\48.png"
  File "..\assets\icons\32.png"
  File "..\assets\icons\16.png"
  File /oname=README.txt "..\build\README_windows.txt"
  WriteUninstaller "$INSTDIR\uninstall.exe"

  CreateShortcut "$SMPROGRAMS\${APP_NAME}.lnk" "$INSTDIR\${EXE}" "" "$INSTDIR\icon.ico" 0
  CreateShortcut "$DESKTOP\${APP_NAME}.lnk" "$INSTDIR\${EXE}" "" "$INSTDIR\icon.ico" 0

  WriteRegStr HKCU "Software\${APP_NAME}" "InstallDir" "$INSTDIR"
  WriteRegStr HKCU "Software\Microsoft\Windows\CurrentVersion\Uninstall\${APP_NAME}" "DisplayName" "${APP_NAME}"
  WriteRegStr HKCU "Software\Microsoft\Windows\CurrentVersion\Uninstall\${APP_NAME}" "DisplayVersion" "${APP_VERSION}"
  WriteRegStr HKCU "Software\Microsoft\Windows\CurrentVersion\Uninstall\${APP_NAME}" "Publisher" "${APP_PUBLISHER}"
  WriteRegStr HKCU "Software\Microsoft\Windows\CurrentVersion\Uninstall\${APP_NAME}" "DisplayIcon" "$INSTDIR\icon.ico"
  WriteRegStr HKCU "Software\Microsoft\Windows\CurrentVersion\Uninstall\${APP_NAME}" "UninstallString" "$\"$INSTDIR\uninstall.exe$\""
  WriteRegDWORD HKCU "Software\Microsoft\Windows\CurrentVersion\Uninstall\${APP_NAME}" "NoModify" 1
  WriteRegDWORD HKCU "Software\Microsoft\Windows\CurrentVersion\Uninstall\${APP_NAME}" "NoRepair" 1
  WriteRegStr HKCU "Software\Microsoft\Windows\CurrentVersion\App Paths\${EXE}" "" "$INSTDIR\${EXE}"
  WriteRegStr HKCU "Software\Microsoft\Windows\CurrentVersion\App Paths\${EXE}" "Path" "$INSTDIR"
SectionEnd

Section "Uninstall"
  SetShellVarContext current
  Delete "$INSTDIR\${EXE}"
  Delete "$INSTDIR\icon.ico"
  Delete "$INSTDIR\icon.svg"
  Delete "$INSTDIR\256.png"
  Delete "$INSTDIR\128.png"
  Delete "$INSTDIR\64.png"
  Delete "$INSTDIR\48.png"
  Delete "$INSTDIR\32.png"
  Delete "$INSTDIR\16.png"
  Delete "$INSTDIR\README.txt"
  Delete "$INSTDIR\uninstall.exe"
  RMDir "$INSTDIR"
  Delete "$SMPROGRAMS\${APP_NAME}.lnk"
  Delete "$DESKTOP\${APP_NAME}.lnk"
  DeleteRegKey HKCU "Software\${APP_NAME}"
  DeleteRegKey HKCU "Software\Microsoft\Windows\CurrentVersion\Uninstall\${APP_NAME}"
  DeleteRegKey HKCU "Software\Microsoft\Windows\CurrentVersion\App Paths\${EXE}"
SectionEnd
