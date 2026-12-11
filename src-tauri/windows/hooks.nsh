; The uninstaller restores the old default of `.qbl` but leaves the key with an empty
; default and the `_backup` value behind: remove it when nothing else claims `.qbl`.
!macro NSIS_HOOK_POSTUNINSTALL
  DeleteRegValue HKCU "Software\Classes\.qbl" "qBitLocal Invite_backup"
  ReadRegStr $0 HKCU "Software\Classes\.qbl" ""
  StrCmp $0 "" 0 +3
    DeleteRegValue HKCU "Software\Classes\.qbl" ""
    DeleteRegKey /ifempty HKCU "Software\Classes\.qbl"
!macroend
