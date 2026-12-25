!include "Win\RestartManager.nsh"

!macro StopInstalledProcess installDir executable
  ${If} ${FileExists} "${installDir}\${executable}"
    Push $0
    !insertmacro RestartManager_ShutdownFile "${installDir}\${executable}" $0
    ${If} $0 != 0
      DetailPrint "${executable}: Restart Manager error $0"
      nsis_tauri_utils::StrReplace "$(failedToKillApp)" "{{product_name}}" "${executable}"
      Pop $0
      MessageBox MB_OK|MB_ICONEXCLAMATION "$0" /SD IDOK
      Pop $0
      Abort
    ${EndIf}
    Pop $0
  ${EndIf}
!macroend

!macro StopInstalledProcesses installDir
  ${If} "${installDir}" != ""
    !insertmacro StopInstalledProcess "${installDir}" "${MAINBINARYNAME}.exe"
    !insertmacro StopInstalledProcess "${installDir}" "ai-reminder.exe"
  ${EndIf}
!macroend

!macro UpdateInstalledHooks installDir
  ${If} "${installDir}" != ""
  ${AndIf} ${FileExists} "${installDir}\ai-reminder.exe"
    nsExec::ExecToLog '"${installDir}\ai-reminder.exe" hooks update'
    Pop $0
    ${If} $0 != 0
      DetailPrint "ai-reminder hooks update exited with $0"
    ${EndIf}
  ${EndIf}
!macroend

!macro RemoveInstalledHooks installDir
  ${If} "${installDir}" != ""
  ${AndIf} ${FileExists} "${installDir}\ai-reminder.exe"
    nsExec::ExecToLog '"${installDir}\ai-reminder.exe" hooks uninstall'
    Pop $0
    ${If} $0 != 0
      DetailPrint "ai-reminder hooks uninstall exited with $0"
    ${EndIf}
  ${EndIf}
!macroend

!macro NSIS_HOOK_PREINSTALL
  !insertmacro StopInstalledProcesses "$INSTDIR"
!macroend

!macro NSIS_HOOK_POSTINSTALL
  !insertmacro UpdateInstalledHooks "$INSTDIR"
!macroend

!macro NSIS_HOOK_PREUNINSTALL
  !insertmacro StopInstalledProcesses "$INSTDIR"
  !insertmacro RemoveInstalledHooks "$INSTDIR"
!macroend
