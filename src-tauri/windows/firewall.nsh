; Lets the phone reach Boxcar through Windows Defender Firewall. The installer
; runs as the person, so this one step asks Windows for administrator rights.
; An existing rule is left alone, so that updates do not ask again.

!macro NSIS_HOOK_POSTINSTALL
  nsExec::Exec 'netsh advfirewall firewall show rule name="Boxcar"'
  Pop $0
  ${If} $0 != 0
    ; Rules Windows made from its own question would override the new one.
    ExecShellWait "runas" "$SYSDIR\cmd.exe" '/c netsh advfirewall firewall delete rule name=all program="$INSTDIR\${MAINBINARYNAME}.exe" & netsh advfirewall firewall add rule name="Boxcar" dir=in action=allow program="$INSTDIR\${MAINBINARYNAME}.exe" protocol=TCP localport=47800 remoteip=localsubnet profile=any' SW_HIDE
  ${EndIf}
!macroend

!macro NSIS_HOOK_PREUNINSTALL
  ${If} $UpdateMode <> 1
    nsExec::Exec 'netsh advfirewall firewall show rule name="Boxcar"'
    Pop $0
    ${If} $0 == 0
      ExecShellWait "runas" "$SYSDIR\netsh.exe" 'advfirewall firewall delete rule name="Boxcar"' SW_HIDE
    ${EndIf}
  ${EndIf}
!macroend
