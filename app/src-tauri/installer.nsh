; Runs inside the installer that Tauri makes. Browsers look for the program that connects
; them to ours in the registry, and only our program knows all the places.

!macro NSIS_HOOK_POSTINSTALL
  ExecWait '"$INSTDIR\${MAINBINARYNAME}.exe" --register-browsers'
!macroend

!macro NSIS_HOOK_PREUNINSTALL
  ExecWait '"$INSTDIR\${MAINBINARYNAME}.exe" --unregister-browsers'
!macroend
