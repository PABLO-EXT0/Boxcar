; Lets the phone reach Boxcar through Windows Defender Firewall. The installer
; runs as the person, so this one step asks Windows for administrator rights.
; A "Boxcar" rule that already points at this install is left alone, so that
; updates do not ask again; one for another path is replaced. Programs are named
; by full path, so that nothing else called netsh can be run in their place.

!macro NSIS_HOOK_POSTINSTALL
  nsExec::Exec '"$SYSDIR\cmd.exe" /s /c ""$SYSDIR\netsh.exe" advfirewall firewall show rule name="Boxcar" verbose | "$SYSDIR\find.exe" /i "$INSTDIR\${MAINBINARYNAME}.exe""'
  Pop $0
  ${If} $0 != 0
    ; Rules Windows made from its own question would override the new one.
    ExecShellWait "runas" "$SYSDIR\cmd.exe" '/s /c ""$SYSDIR\netsh.exe" advfirewall firewall delete rule name="Boxcar" & "$SYSDIR\netsh.exe" advfirewall firewall delete rule name=all program="$INSTDIR\${MAINBINARYNAME}.exe" & "$SYSDIR\netsh.exe" advfirewall firewall add rule name="Boxcar" dir=in action=allow program="$INSTDIR\${MAINBINARYNAME}.exe" protocol=TCP localport=47800 remoteip=localsubnet profile=any"' SW_HIDE
  ${EndIf}
!macroend

!macro NSIS_HOOK_PREUNINSTALL
  ${If} $UpdateMode <> 1
    nsExec::Exec '"$SYSDIR\netsh.exe" advfirewall firewall show rule name="Boxcar"'
    Pop $0
    ${If} $0 == 0
      ExecShellWait "runas" "$SYSDIR\netsh.exe" 'advfirewall firewall delete rule name="Boxcar"' SW_HIDE
    ${EndIf}
  ${EndIf}
!macroend
