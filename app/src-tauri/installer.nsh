; Runs inside the installer that Tauri makes. Browsers look for the program that connects
; them to ours in the registry, and only our program knows all the places.

; An open browser keeps that program running, so it can neither be replaced nor deleted. But
; it can be moved: the browser goes on with the old one until it is closed.
!macro MOVE_NATIVE_HOST_AWAY
  ${If} ${FileExists} "$INSTDIR\nexload-native-host.exe"
    GetTempFileName $0
    Delete $0
    Rename "$INSTDIR\nexload-native-host.exe" $0
    ; Works if it was not running. Otherwise Windows cleans up the folder at some time.
    Delete $0
  ${EndIf}
!macroend

; Next, the installer gives up if it cannot close everything that uses our program. Shortly
; after the program has ended, that can be a virus scanner. Waits for up to three seconds; if
; the program is really running, the installer asks about it as usual.
!macro WAIT_FOR_PROGRAM
  ${For} $1 1 12
    ${IfNot} ${FileExists} "$INSTDIR\${MAINBINARYNAME}.exe"
      ${ExitFor}
    ${EndIf}
    ClearErrors
    FileOpen $0 "$INSTDIR\${MAINBINARYNAME}.exe" a
    ${IfNot} ${Errors}
      FileClose $0
      ${ExitFor}
    ${EndIf}
    Sleep 250
  ${Next}
  ClearErrors
!macroend

!macro NSIS_HOOK_PREINSTALL
  !insertmacro MOVE_NATIVE_HOST_AWAY
  !insertmacro WAIT_FOR_PROGRAM
!macroend

!macro NSIS_HOOK_POSTINSTALL
  ExecWait '"$INSTDIR\${MAINBINARYNAME}.exe" --register-browsers'
!macroend

!macro NSIS_HOOK_PREUNINSTALL
  ExecWait '"$INSTDIR\${MAINBINARYNAME}.exe" --unregister-browsers'
  !insertmacro MOVE_NATIVE_HOST_AWAY
  !insertmacro WAIT_FOR_PROGRAM
!macroend

; "Delete the application data" knows only the folders that Tauri would use. Ours can be the
; one that holds the program, so this names everything and leaves files of the user alone.
!macro NSIS_HOOK_POSTUNINSTALL
  ${If} $DeleteAppDataCheckboxState = 1
  ${AndIf} $UpdateMode <> 1
    Delete "$LOCALAPPDATA\Nexload\downloads.db"
    Delete "$LOCALAPPDATA\Nexload\downloads.db-shm"
    Delete "$LOCALAPPDATA\Nexload\downloads.db-wal"
    RMDir /r "$LOCALAPPDATA\Nexload\logs"
    RMDir /r "$LOCALAPPDATA\Nexload\webview"
    RMDir /r "$LOCALAPPDATA\Nexload\components"
    RMDir /r "$LOCALAPPDATA\Nexload\cli"
    RMDir "$LOCALAPPDATA\Nexload"
  ${EndIf}
!macroend
