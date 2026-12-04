; XDM NSIS hooks: register / unregister the browser native messaging host.
!macro NSIS_HOOK_POSTINSTALL
  ExecWait '"$INSTDIR\xdm.exe" --register-native-hosts'
!macroend

!macro NSIS_HOOK_PREUNINSTALL
  DeleteRegKey HKCU "Software\Google\Chrome\NativeMessagingHosts\com.xdmmanager.host"
  DeleteRegKey HKCU "Software\Microsoft\Edge\NativeMessagingHosts\com.xdmmanager.host"
  DeleteRegKey HKCU "Software\BraveSoftware\Brave-Browser\NativeMessagingHosts\com.xdmmanager.host"
  DeleteRegKey HKCU "Software\Chromium\NativeMessagingHosts\com.xdmmanager.host"
  DeleteRegKey HKCU "Software\Vivaldi\NativeMessagingHosts\com.xdmmanager.host"
  DeleteRegKey HKCU "Software\Mozilla\NativeMessagingHosts\com.xdmmanager.host"
!macroend
