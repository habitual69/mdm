; mDm Media Download Manager — Self-Contained Windows NSIS Installer Script
Unicode True

!define PRODUCT_NAME "mDm Media Download Manager"
!define PRODUCT_SHORT_NAME "mDm"
; package-windows.ps1 passes the version from Cargo.toml.
!ifndef PRODUCT_VERSION
    !error "Run scripts\package-windows.ps1 instead of compiling this file directly."
!endif
!define PRODUCT_PUBLISHER "mDm Project"
!define PRODUCT_WEB_SITE "https://github.com/habitual69/mdm"
!define MAIN_EXE "mDm Media Download Manager.exe"

!include "MUI2.nsh"
!include "FileFunc.nsh"
!include "LogicLib.nsh"

; Installer Attributes
Name "${PRODUCT_NAME}"
OutFile "..\dist\mDm_Setup_${PRODUCT_VERSION}_x64.exe"
InstallDir "$LOCALAPPDATA\Programs\mDm Media Download Manager"
InstallDirRegKey HKCU "Software\mDm" "InstallDir"
RequestExecutionLevel user
SetCompressor /SOLID lzma

; Interface Settings
!define MUI_ABORTWARNING
!define MUI_ICON "..\mdm-app\icons\icon.ico"
!define MUI_UNICON "..\mdm-app\icons\icon.ico"

; Installer Pages
!insertmacro MUI_PAGE_WELCOME
!insertmacro MUI_PAGE_DIRECTORY
!insertmacro MUI_PAGE_INSTFILES

; Finish Page options
!define MUI_FINISHPAGE_RUN "$INSTDIR\${MAIN_EXE}"
!define MUI_FINISHPAGE_RUN_TEXT "Launch ${PRODUCT_NAME}"
!define MUI_FINISHPAGE_SHOWREADME ""
!define MUI_FINISHPAGE_SHOWREADME_CHECKED
!define MUI_FINISHPAGE_SHOWREADME_TEXT "Open Browser Extension folder to install"
!define MUI_FINISHPAGE_SHOWREADME_FUNCTION OpenExtensionFolder
!insertmacro MUI_PAGE_FINISH

; Uninstaller Pages
!insertmacro MUI_UNPAGE_CONFIRM
!insertmacro MUI_UNPAGE_INSTFILES

!insertmacro MUI_LANGUAGE "English"

; ---------------------------------------------------------------------------
; mDm updates itself with "/S /UPDATE /D=<folder>": without questions, and it
; opens again in the end, whether or not that worked.
; ---------------------------------------------------------------------------
Var IsUpdate

Function .onInit
    StrCpy $IsUpdate 0
    ${GetParameters} $0
    ClearErrors
    ${GetOptions} $0 "/UPDATE" $1
    ${IfNot} ${Errors}
        StrCpy $IsUpdate 1
    ${EndIf}
FunctionEnd

Function OpenAfterUpdate
    ${If} $IsUpdate = 1
    ${AndIf} ${FileExists} "$INSTDIR\${MAIN_EXE}"
        Exec '"$INSTDIR\${MAIN_EXE}"'
    ${EndIf}
FunctionEnd

Function .onInstSuccess
    Call OpenAfterUpdate
FunctionEnd

Function .onInstFailed
    Call OpenAfterUpdate
FunctionEnd

; ---------------------------------------------------------------------------
; Helper function to open extension folder on completion if requested
; ---------------------------------------------------------------------------
Function OpenExtensionFolder
    ${If} ${FileExists} "$INSTDIR\extension\manifest.json"
        ExecShell "explore" "$INSTDIR\extension"
    ${EndIf}
FunctionEnd

; ---------------------------------------------------------------------------
; Stop what runs from the installation folder (and its children). Programs with
; the same name elsewhere, such as the user's own aria2c, are left alone.
; ---------------------------------------------------------------------------
!macro StopRunning
    DetailPrint "Closing running instances of ${PRODUCT_NAME}..."
    System::Call 'kernel32::SetEnvironmentVariable(t "MDM_INSTDIR", t "$INSTDIR\")'
    ; Sysnative: a 32-bit PowerShell does not see the paths of 64-bit programs.
    nsExec::Exec `"$WINDIR\Sysnative\WindowsPowerShell\v1.0\powershell.exe" -NoProfile -NonInteractive -Command "Get-Process | Where-Object { $$_.Path -and $$_.Path.StartsWith($$env:MDM_INSTDIR, 'OrdinalIgnoreCase') -and $$_.Name -ne 'uninstall' } | ForEach-Object { taskkill.exe /F /T /PID $$_.Id }"`
    Pop $0
    Sleep 800
!macroend

; ---------------------------------------------------------------------------
; Main Installation Section
; ---------------------------------------------------------------------------
Section "MainSection" SEC01
    SetShellVarContext current

    ; mDm has started this and is about to end. Stopping it earlier would also
    ; stop its child: this installer.
    ${If} $IsUpdate = 1
        Sleep 2000
    ${EndIf}
    !insertmacro StopRunning

    SetOutPath "$INSTDIR"
    SetOverwrite on

    ; 1. Root application files
    File "..\dist\package\${MAIN_EXE}"
    File /oname=app-icon.ico "..\mdm-app\icons\icon.ico"

    ; 2. Bundled dependencies
    SetOutPath "$INSTDIR\bin"
    File "..\dist\package\bin\yt-dlp.exe"
    File "..\dist\package\bin\aria2c.exe"
    File "..\dist\package\bin\mdm.exe"
    File "..\dist\package\bin\ffmpeg.exe"
    File "..\dist\package\bin\ffprobe.exe"

    ; 3. Bundled browser extension
    SetOutPath "$INSTDIR\extension"
    File /r "..\dist\package\extension\*.*"

    ; 4. Versions up to 0.1.0-alpha.4 needed WebView2
    Delete "$INSTDIR\WebView2Loader.dll"
    Delete "$INSTDIR\bin\WebView2Loader.dll"
    Delete "$INSTDIR\bin\MicrosoftEdgeWebview2Setup.exe"

    ; 5. Create Start Menu Shortcuts
    SetOutPath "$INSTDIR"
    CreateDirectory "$SMPROGRAMS\${PRODUCT_NAME}"
    CreateShortcut "$SMPROGRAMS\${PRODUCT_NAME}\${PRODUCT_NAME}.lnk" "$INSTDIR\${MAIN_EXE}" "" "$INSTDIR\app-icon.ico" 0
    CreateShortcut "$SMPROGRAMS\${PRODUCT_NAME}\Uninstall ${PRODUCT_NAME}.lnk" "$INSTDIR\uninstall.exe" "" "$INSTDIR\uninstall.exe" 0

    ; 5. Create Desktop Shortcut
    ; (an update does not bring back one that was deleted)
    ${If} $IsUpdate = 0
        CreateShortcut "$DESKTOP\${PRODUCT_NAME}.lnk" "$INSTDIR\${MAIN_EXE}" "" "$INSTDIR\app-icon.ico" 0
    ${EndIf}

    ; 6. Write Registry entries for Add/Remove Programs
    WriteRegStr HKCU "Software\mDm" "InstallDir" "$INSTDIR"
    WriteRegStr HKCU "Software\Microsoft\Windows\CurrentVersion\Uninstall\mDm" "DisplayName" "${PRODUCT_NAME}"
    WriteRegStr HKCU "Software\Microsoft\Windows\CurrentVersion\Uninstall\mDm" "DisplayIcon" "$INSTDIR\${MAIN_EXE},0"
    WriteRegStr HKCU "Software\Microsoft\Windows\CurrentVersion\Uninstall\mDm" "DisplayVersion" "${PRODUCT_VERSION}"
    WriteRegStr HKCU "Software\Microsoft\Windows\CurrentVersion\Uninstall\mDm" "Publisher" "${PRODUCT_PUBLISHER}"
    WriteRegStr HKCU "Software\Microsoft\Windows\CurrentVersion\Uninstall\mDm" "URLInfoAbout" "${PRODUCT_WEB_SITE}"
    WriteRegStr HKCU "Software\Microsoft\Windows\CurrentVersion\Uninstall\mDm" "UninstallString" '"$INSTDIR\uninstall.exe"'
    WriteRegStr HKCU "Software\Microsoft\Windows\CurrentVersion\Uninstall\mDm" "InstallLocation" "$INSTDIR"
    WriteRegDWORD HKCU "Software\Microsoft\Windows\CurrentVersion\Uninstall\mDm" "NoModify" 1
    WriteRegDWORD HKCU "Software\Microsoft\Windows\CurrentVersion\Uninstall\mDm" "NoRepair" 1

    ; Estimate installed size
    ${GetSize} "$INSTDIR" "/S=0K" $0 $1 $2
    IntFmt $0 "0x%08X" $0
    WriteRegDWORD HKCU "Software\Microsoft\Windows\CurrentVersion\Uninstall\mDm" "EstimatedSize" "$0"

    ; 7. Write Uninstaller
    WriteUninstaller "$INSTDIR\uninstall.exe"
SectionEnd

; ---------------------------------------------------------------------------
; Uninstaller Section
; ---------------------------------------------------------------------------
Section "Uninstall"
    SetShellVarContext current

    ; 1. Terminate running application and background engines
    !insertmacro StopRunning

    ; 2. Remove shortcuts
    Delete "$DESKTOP\${PRODUCT_NAME}.lnk"
    Delete "$SMPROGRAMS\${PRODUCT_NAME}\${PRODUCT_NAME}.lnk"
    Delete "$SMPROGRAMS\${PRODUCT_NAME}\Uninstall ${PRODUCT_NAME}.lnk"
    RMDir "$SMPROGRAMS\${PRODUCT_NAME}"

    ; 3. Remove what was installed, and nothing else: the user may have chosen a
    ; folder that holds other things. RMDir without /r only removes empty folders.
    Delete "$INSTDIR\bin\yt-dlp.exe"
    Delete "$INSTDIR\bin\aria2c.exe"
    Delete "$INSTDIR\bin\mdm.exe"
    Delete "$INSTDIR\bin\ffmpeg.exe"
    Delete "$INSTDIR\bin\ffprobe.exe"
    Delete "$INSTDIR\bin\MicrosoftEdgeWebview2Setup.exe"
    Delete "$INSTDIR\bin\WebView2Loader.dll" ; installed by 0.1.0-alpha.4 and older
    RMDir "$INSTDIR\bin"
    !include "..\dist\uninstall-extension.nsh"
    RMDir "$INSTDIR\extension\icons"
    RMDir "$INSTDIR\extension"
    Delete "$INSTDIR\${MAIN_EXE}"
    Delete "$INSTDIR\WebView2Loader.dll"
    Delete "$INSTDIR\app-icon.ico"
    Delete "$INSTDIR\uninstall.exe"
    RMDir "$INSTDIR"

    ; 4. Remove registry keys
    DeleteRegKey HKCU "Software\Microsoft\Windows\CurrentVersion\Uninstall\mDm"
    DeleteRegKey HKCU "Software\mDm"
    ; "Launch at login" of the app's settings
    DeleteRegValue HKCU "Software\Microsoft\Windows\CurrentVersion\Run" "mDm"
SectionEnd
