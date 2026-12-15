Unicode true
RequestExecutionLevel user

!include "LogicLib.nsh"
!include "FileFunc.nsh"
!include "WordFunc.nsh"
!include "x64.nsh"

!ifndef INVID_VERSION
  !error "Define INVID_VERSION with the native release version."
!endif
!ifndef INVID_EXE
  !error "Define INVID_EXE with the path to the native executable."
!endif
!ifndef INVID_OUTPUT
  !error "Define INVID_OUTPUT with the path to the installer output."
!endif

!define PRODUCT "Invid Desktop"
!define APP "invid-desktop-app.exe"
!define UNINSTALL "uninstall.exe"
!define KEY "Software\Microsoft\Windows\CurrentVersion\Uninstall\${PRODUCT}"
!define OLD_KEY "Software\invid\${PRODUCT}"
!define RUN_KEY "Software\Microsoft\Windows\CurrentVersion\Run"
!define STAGE ".invid-install-stage"
!define BRIDGE_RECOVERY ".invid-bridge-recovery"
!define PROFILE "au.invid.desktop"
!define BRIDGE "1.0.0"
!define NATIVE_MIN "1.1.0"

Name "${PRODUCT}"
Caption "${PRODUCT} Setup"
OutFile "${INVID_OUTPUT}"
Icon "../../../src-tauri/icons/icon.ico"
UninstallIcon "../../../src-tauri/icons/icon.ico"
InstallDir "$LOCALAPPDATA\${PRODUCT}"
SetCompressor /SOLID lzma

Page instfiles
UninstPage uninstConfirm
UninstPage instfiles

Var Fresh
Var InstalledVersion
Var NativeMarker
Var StageDir
Var AppBackedUp
Var UninstallerBackedUp
Var AppReplaced
Var UninstallerReplaced
Var MarkerChanged
Var Failure
Var GuardFailure
Var Updating
Var Restart

; Strip the legacy InstallLocation quotes before assigning to $INSTDIR.
; Expanding $INSTDIR sanitizes paths and would strip the quoted drive colon.
!macro RegisteredPath
  ReadRegStr $0 HKCU "${KEY}" "InstallLocation"
  StrCpy $1 $0 1
  ${If} $1 == '$\"'
    StrCpy $0 $0 "" 1
    StrCpy $1 $0 1 -1
    ${If} $1 == '$\"'
      StrCpy $0 $0 -1
    ${Else}
      StrCpy $0 ""
    ${EndIf}
  ${EndIf}
  StrCpy $INSTDIR $0
!macroend

!macro RefuseRunning
  ; Check the process rather than relying on whether Windows permits a rename.
  StrCpy $2 0
  running_poll:
  nsExec::ExecToStack /TIMEOUT=5000 '"$SYSDIR\tasklist.exe" /NH /FO CSV /FI "IMAGENAME eq ${APP}"'
  Pop $0
  Pop $1
  ${If} $0 != "0"
    MessageBox MB_OK|MB_ICONSTOP "Setup could not check whether Invid is running." /SD IDOK
    SetErrorLevel 16
    Abort
  ${EndIf}
  StrCpy $1 $1 23
  ${If} $1 == '$\"${APP}$\"'
    ${If} $Updating == 1
    ${AndIf} $2 < 10
      IntOp $2 $2 + 1
      Sleep 500
      Goto running_poll
    ${EndIf}
    MessageBox MB_OK|MB_ICONSTOP "Quit Invid from the notification area and run setup again." /SD IDOK
    SetErrorLevel 17
    Abort
  ${EndIf}
!macroend

; GetFileAttributes detects even empty roots, hidden files and junction entries.
!macro RejectExisting PATH
  StrCpy $3 "${PATH}"
  System::Call 'kernel32::GetFileAttributesW(w r3)i.r4 ?e'
  Pop $2
  ${If} $4 != -1
    Goto ambiguous
  ${EndIf}
  ${If} $2 != 2
  ${AndIf} $2 != 3
    Goto ambiguous
  ${EndIf}
!macroend

!macro OrdinaryFile PATH FAILED
  StrCpy $3 "${PATH}"
  System::Call 'kernel32::GetFileAttributesW(w r3)i.r4'
  ; Reject directories and reparse points.
  IntOp $0 $4 & 0x410
  ${If} $0 != 0
    Goto ${FAILED}
  ${EndIf}
!macroend

Function .onInit
  SetShellVarContext current
  ${IfNot} ${RunningX64}
    Goto incompatible
  ${EndIf}
  SetRegView 64
  ${GetParameters} $5
  ClearErrors
  ${GetOptions} $5 "/P" $0
  ${IfNot} ${Errors}
    SetAutoClose true
  ${EndIf}
  ClearErrors
  ${GetOptions} $5 "/UPDATE" $0
  ${IfNot} ${Errors}
    StrCpy $Updating 1
  ${EndIf}
  ClearErrors
  ${GetOptions} $5 "/R" $0
  ${IfNot} ${Errors}
    StrCpy $Restart 1
  ${EndIf}

  ${VersionCompare} "${INVID_VERSION}" "${NATIVE_MIN}" $0
  ${If} $0 == 2
    Goto incompatible
  ${EndIf}

  ; All-user installs are outside this per-user migration.
  StrCpy $GuardFailure 20
  ReadRegStr $0 HKLM "${KEY}" "InstallLocation"
  ReadRegStr $1 HKLM "${KEY}" "DisplayVersion"
  ${If} $0 != ""
  ${OrIf} $1 != ""
    Goto ambiguous
  ${EndIf}
  SetRegView 32
  ReadRegStr $0 HKLM "${KEY}" "InstallLocation"
  ReadRegStr $1 HKLM "${KEY}" "DisplayVersion"
  SetRegView 64
  ${If} $0 != ""
  ${OrIf} $1 != ""
    Goto ambiguous
  ${EndIf}

  ReadRegStr $InstalledVersion HKCU "${KEY}" "DisplayVersion"
  !insertmacro RegisteredPath
  ReadRegDWORD $NativeMarker HKCU "${KEY}" "InvidNative"
  ${If} $INSTDIR == ""
  ${AndIf} $InstalledVersion == ""
    Goto fresh
  ${EndIf}

  StrCpy $Fresh 0
  StrCpy $GuardFailure 21
  StrCpy $0 $INSTDIR 2 1
  ${If} $0 != ":\"
    Goto ambiguous
  ${EndIf}
  GetFullPathName $INSTDIR "$INSTDIR"
  StrLen $0 $INSTDIR
  ${If} $0 < 4
    Goto ambiguous
  ${EndIf}
  StrCpy $GuardFailure 22
  ReadRegStr $0 HKCU "${KEY}" "MainBinaryName"
  ${If} $0 != "${APP}"
  ${AndIf} $0 != "invid-desktop-app"
    Goto ambiguous
  ${EndIf}
  !insertmacro OrdinaryFile "$INSTDIR\${APP}" ambiguous
  !insertmacro OrdinaryFile "$INSTDIR\${UNINSTALL}" ambiguous
  ${If} $NativeMarker == 1
    StrCpy $GuardFailure 23
    ${VersionCompare} "$InstalledVersion" "${NATIVE_MIN}" $0
    ${If} $0 == 2
      Goto ambiguous
    ${EndIf}
    ${VersionCompare} "${INVID_VERSION}" "$InstalledVersion" $0
    ${If} $0 == 2
      Goto downgrade
    ${EndIf}
  ${Else}
    ${If} $InstalledVersion != "${BRIDGE}"
    ${OrIf} $NativeMarker != ""
      Goto bridge_required
    ${EndIf}
    StrCpy $GuardFailure 24
    !insertmacro RejectExisting "$INSTDIR\${BRIDGE_RECOVERY}"
    !insertmacro OrdinaryFile "$APPDATA\${PROFILE}\handoff-v1.sealed" bridge_required
    ClearErrors
    FileOpen $0 "$APPDATA\${PROFILE}\handoff-v1.sealed" r
    IfErrors bridge_required
    ClearErrors
    FileSeek $0 0 END $1
    FileClose $0
    ${If} ${Errors}
    ${OrIf} $1 <= 0
      Goto bridge_required
    ${EndIf}
  ${EndIf}
  Return

fresh:
  ; An unrecognised registration, autostart entry or profile may still hold
  ; recoverable data. In that case require the original installation.
  StrCpy $GuardFailure 25
  EnumRegValue $0 HKCU "${KEY}" 0
  EnumRegKey $1 HKCU "${KEY}" 0
  ReadRegStr $2 HKCU "${KEY}" ""
  ${If} $0 != ""
  ${OrIf} $1 != ""
  ${OrIf} $2 != ""
  ${OrIf} $NativeMarker != ""
  ${OrIf} $Updating == 1
    Goto ambiguous
  ${EndIf}
  ReadRegStr $0 HKCU "${OLD_KEY}" ""
  ReadRegStr $1 HKCU "${RUN_KEY}" "${PRODUCT}"
  ${If} $0 != ""
  ${OrIf} $1 != ""
    Goto ambiguous
  ${EndIf}
  StrCpy $INSTDIR "$LOCALAPPDATA\${PRODUCT}"
  StrCpy $GuardFailure 26
  !insertmacro RejectExisting "$INSTDIR"
  !insertmacro RejectExisting "$APPDATA\${PROFILE}"
  !insertmacro RejectExisting "$LOCALAPPDATA\${PROFILE}"
  IfSilent ambiguous
  MessageBox MB_YESNO|MB_ICONQUESTION|MB_DEFBUTTON2 "Set up a new Invid profile for this Windows account?" /SD IDNO IDYES fresh_confirmed
  Abort
fresh_confirmed:
  StrCpy $Fresh 1
  Return

incompatible:
  MessageBox MB_OK|MB_ICONSTOP "This setup requires a compatible 64-bit version of Windows and a native Invid package." /SD IDOK
  SetErrorLevel 10
  Abort
downgrade:
  MessageBox MB_OK|MB_ICONSTOP "A newer native version of Invid is already installed." /SD IDOK
  SetErrorLevel 11
  Abort
bridge_required:
  MessageBox MB_OK|MB_ICONSTOP "Open Invid 1.0.0 in the original Windows profile and prepare its upgrade before running this installer." /SD IDOK
  SetErrorLevel 12
  Abort
ambiguous:
  MessageBox MB_OK|MB_ICONSTOP "Setup could not verify the existing Invid installation or profile. Keep those files and reopen Invid 1.0.0 before trying again." /SD IDOK
  SetErrorLevel $GuardFailure
  Abort
FunctionEnd

Section "Install"
  !insertmacro RefuseRunning
  StrCpy $StageDir "$INSTDIR\${STAGE}"
  ${If} $Fresh == 1
    StrCpy $3 $INSTDIR
    System::Call 'kernel32::CreateDirectoryW(w r3,p 0)i.r4'
    ${If} $4 == 0
      Goto occupied
    ${EndIf}
  ${EndIf}
  StrCpy $3 $StageDir
  System::Call 'kernel32::CreateDirectoryW(w r3,p 0)i.r4'
  ${If} $4 == 0
    Goto occupied
  ${EndIf}
  ; Keep recovery files on the same volume as the installed executable.
  StrCpy $Failure "Setup could not stage the native files."
  SetOutPath "$StageDir"
  ClearErrors
  File /oname=new-app.exe "${INVID_EXE}"
  IfErrors rollback
  ClearErrors
  WriteUninstaller "$StageDir\new-uninstall.exe"
  IfErrors rollback
  SetOutPath "$INSTDIR"

  StrCpy $Failure "Setup could not replace the installed files."
  ${If} $Fresh == 0
    ClearErrors
    Rename "$INSTDIR\${APP}" "$StageDir\previous-app.exe"
    IfErrors rollback
    StrCpy $AppBackedUp 1
    ClearErrors
    Rename "$INSTDIR\${UNINSTALL}" "$StageDir\previous-uninstall.exe"
    IfErrors rollback
    StrCpy $UninstallerBackedUp 1
  ${EndIf}
  ClearErrors
  Rename "$StageDir\new-app.exe" "$INSTDIR\${APP}"
  IfErrors rollback
  StrCpy $AppReplaced 1
  ClearErrors
  Rename "$StageDir\new-uninstall.exe" "$INSTDIR\${UNINSTALL}"
  IfErrors rollback
  StrCpy $UninstallerReplaced 1

  StrCpy $Failure "Setup could not register the new version."
  ${If} $Fresh == 1
    ClearErrors
    WriteRegStr HKCU "${KEY}" "DisplayName" "${PRODUCT}"
    WriteRegStr HKCU "${KEY}" "InstallLocation" '$\"$INSTDIR$\"'
    WriteRegStr HKCU "${KEY}" "MainBinaryName" "${APP}"
    WriteRegStr HKCU "${KEY}" "UninstallString" '$\"$INSTDIR\${UNINSTALL}$\"'
    WriteRegDWORD HKCU "${KEY}" "NoModify" 1
    WriteRegDWORD HKCU "${KEY}" "NoRepair" 1
    IfErrors rollback
  ${EndIf}
  ClearErrors
  WriteRegDWORD HKCU "${KEY}" "InvidNative" 1
  IfErrors rollback
  StrCpy $MarkerChanged 1
  ClearErrors
  WriteRegStr HKCU "${KEY}" "DisplayVersion" "${INVID_VERSION}"
  IfErrors rollback

  ; DPAPI and profile validation happen when the native app starts.
  ; Retain the previous bridge binaries so an unreadable handoff can be retried.
  ${If} $InstalledVersion == "${BRIDGE}"
    ClearErrors
    Rename "$StageDir" "$INSTDIR\${BRIDGE_RECOVERY}"
    ${If} ${Errors}
      DetailPrint "Bridge recovery files retained in $StageDir."
    ${EndIf}
  ${Else}
    Delete "$StageDir\previous-app.exe"
    Delete "$StageDir\previous-uninstall.exe"
    RMDir "$StageDir"
  ${EndIf}
  ${If} $Fresh == 1
    CreateShortCut "$SMPROGRAMS\${PRODUCT}.lnk" "$INSTDIR\${APP}"
    Exec '$\"$INSTDIR\${APP}$\" --first-install'
  ${ElseIf} $Restart == 1
    Exec '$\"$INSTDIR\${APP}$\"'
  ${EndIf}
  Goto done

rollback:
  SetOutPath "$INSTDIR"
  ${If} $Fresh == 1
    ClearErrors
    DeleteRegKey HKCU "${KEY}"
  ${ElseIf} $MarkerChanged == 1
  ${AndIf} $NativeMarker != 1
    ClearErrors
    DeleteRegValue HKCU "${KEY}" "InvidNative"
    IfErrors recovery
  ${EndIf}
  ${If} $UninstallerReplaced == 1
    ClearErrors
    Delete "$INSTDIR\${UNINSTALL}"
    IfErrors recovery
  ${EndIf}
  ${If} $AppReplaced == 1
    ClearErrors
    Delete "$INSTDIR\${APP}"
    IfErrors recovery
  ${EndIf}
  ${If} $UninstallerBackedUp == 1
    ClearErrors
    Rename "$StageDir\previous-uninstall.exe" "$INSTDIR\${UNINSTALL}"
    IfErrors recovery
  ${EndIf}
  ${If} $AppBackedUp == 1
    ClearErrors
    Rename "$StageDir\previous-app.exe" "$INSTDIR\${APP}"
    IfErrors recovery
  ${EndIf}
  Delete "$StageDir\new-app.exe"
  Delete "$StageDir\new-uninstall.exe"
  RMDir "$StageDir"
  SetOutPath "$TEMP"
  ${If} $Fresh == 1
    RMDir "$INSTDIR"
  ${EndIf}
  MessageBox MB_OK|MB_ICONSTOP "$Failure" /SD IDOK
  SetErrorLevel 14
  Abort
recovery:
  MessageBox MB_OK|MB_ICONSTOP "$Failure Recovery files were retained in $StageDir." /SD IDOK
  SetErrorLevel 15
  Abort
occupied:
  MessageBox MB_OK|MB_ICONSTOP "Setup could not reserve the install directory. Retain any files in $StageDir before retrying." /SD IDOK
  SetErrorLevel 18
  Abort
done:
SectionEnd

Function un.onInit
  SetShellVarContext current
  SetRegView 64
  StrCpy $5 $INSTDIR
  !insertmacro RegisteredPath
  ReadRegDWORD $0 HKCU "${KEY}" "InvidNative"
  ${If} $0 != 1
  ${OrIf} $5 != $INSTDIR
    Abort
  ${EndIf}
  StrCpy $3 "$INSTDIR\${STAGE}"
  System::Call 'kernel32::GetFileAttributesW(w r3)i.r4'
  ${If} $4 != -1
    MessageBox MB_OK|MB_ICONSTOP "An interrupted install needs recovery before you can uninstall Invid." /SD IDOK
    Abort
  ${EndIf}
FunctionEnd

Section "Uninstall"
  !insertmacro RefuseRunning
  ClearErrors
  Delete "$INSTDIR\${APP}"
  IfErrors uninstall_failed
  DeleteRegValue HKCU "${RUN_KEY}" "${PRODUCT}"
  DeleteRegKey HKCU "${KEY}"
  Delete "$SMPROGRAMS\${PRODUCT}.lnk"
  Delete "$INSTDIR\${UNINSTALL}"
  RMDir "$INSTDIR"
  Goto uninstall_done
uninstall_failed:
  MessageBox MB_OK|MB_ICONSTOP "Setup could not remove the installed executable. Quit Invid and retry." /SD IDOK
  Abort
uninstall_done:
SectionEnd
