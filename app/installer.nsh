; Runs inside the installer that Tauri builds, as administrator.
!macro NSIS_HOOK_PREINSTALL
  ; An older service holds the file that is about to be replaced. Paired phones stay.
  nsExec::Exec 'net stop Reach /y'
  Pop $0
  nsExec::Exec 'taskkill /IM reach-host.exe /F'
  Pop $0
  ; Also one started from a downloaded folder; it would keep the new one from opening.
  nsExec::Exec 'taskkill /IM Reach.exe /F'
  Pop $0
  Sleep 500
!macroend

!macro NSIS_HOOK_POSTINSTALL
  nsExec::ExecToLog '"$INSTDIR\reach-host.exe" install'
  Pop $0
  ${If} $0 != 0
    MessageBox MB_OK|MB_ICONEXCLAMATION "Reach is installed, but its service did not start. Open Reach and choose Set up again." /SD IDOK
  ${EndIf}
!macroend

!macro NSIS_HOOK_PREUNINSTALL
  StrCpy $1 ""
  ${If} $DeleteAppDataCheckboxState = 1
  ${AndIf} $UpdateMode <> 1
    StrCpy $1 " --all"
  ${EndIf}
  nsExec::ExecToLog '"$INSTDIR\reach-host.exe" uninstall$1'
  Pop $0
  Sleep 500
!macroend
