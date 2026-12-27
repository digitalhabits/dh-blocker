; Classroom's own installer steps. Separate from hooks.nsh, which cleans up
; after old versions of the ordinary Blocker. Both can be installed on one PC,
; so nothing here may touch the other. Programs are stopped by file name, which
; is why Classroom's differs (mainBinaryName in tauri.classroom.windows.conf.json).

!macro NSIS_HOOK_POSTINSTALL
  ; A second copy only brings the first one forward, so this is safe beside
  ; the finish page's own "Run" box.
  Exec '"$INSTDIR\${MAINBINARYNAME}.exe"'
!macroend

!macro NSIS_HOOK_PREUNINSTALL
  ; Classroom has no quit button, so stop it here instead of asking.
  !if "${INSTALLMODE}" == "currentUser"
    nsis_tauri_utils::KillProcessCurrentUser "${MAINBINARYNAME}.exe"
  !else
    nsis_tauri_utils::KillProcess "${MAINBINARYNAME}.exe"
  !endif
  Pop $R0
  Sleep 500
  ; Removes the browsers' link to Focus and the login item, then exits.
  ExecWait '"$INSTDIR\${MAINBINARYNAME}.exe" --uninstall'
!macroend
