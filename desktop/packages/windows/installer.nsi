Unicode true
ManifestDPIAware true
ManifestDPIAwareness PerMonitorV2
RequestExecutionLevel admin
SetCompressor /SOLID lzma
SetCompressorDictSize 32
SetDatablockOptimize on

!include MUI2.nsh
!include LogicLib.nsh
!include FileFunc.nsh
!include x64.nsh
!include WinVer.nsh

!define PRODUCT "Clash Phoenix"
!define UNINSTALL_KEY "Software\Microsoft\Windows\CurrentVersion\Uninstall\${PRODUCT}"
!define SERVICE "clash_phoenix_service"
!define SERVICE_KEY "SYSTEM\CurrentControlSet\Services\${SERVICE}"
!define MUI_ICON "${ASSETS}\icons\icon.ico"
!define MUI_UNICON "${ASSETS}\icons\icon.ico"
!define MUI_ABORTWARNING
!define MUI_LANGDLL_REGISTRY_ROOT "HKCU"
!define MUI_LANGDLL_REGISTRY_KEY "Software\Clash Phoenix\Clash Phoenix"
!define MUI_LANGDLL_REGISTRY_VALUENAME "Installer Language"

Name "${PRODUCT}"
OutFile "${OUTPUT}"
!if "${ARCH}" == "ia32"
  InstallDir "$PROGRAMFILES32\${PRODUCT}"
!else
  InstallDir "$PROGRAMFILES64\${PRODUCT}"
!endif
VIProductVersion "${NUMERIC_VERSION}"
VIAddVersionKey "ProductName" "${PRODUCT}"
VIAddVersionKey "FileDescription" "${PRODUCT} Setup"
VIAddVersionKey "LegalCopyright" "Clash Phoenix contributors, GPL-3.0-only"
VIAddVersionKey "FileVersion" "${VERSION}"
VIAddVersionKey "ProductVersion" "${VERSION}"

Var RestartAfter
Var IsUpdate
Var PreviousPhoenix

!insertmacro MUI_PAGE_WELCOME
!insertmacro MUI_PAGE_LICENSE "${ASSETS}\..\LICENSE"
!insertmacro MUI_PAGE_INSTFILES
!define MUI_FINISHPAGE_RUN
!define MUI_FINISHPAGE_RUN_FUNCTION LaunchPhoenix
!insertmacro MUI_PAGE_FINISH
!insertmacro MUI_UNPAGE_CONFIRM
!insertmacro MUI_UNPAGE_INSTFILES
!insertmacro MUI_LANGUAGE "English"
!insertmacro MUI_LANGUAGE "SimpChinese"
!insertmacro MUI_LANGUAGE "Russian"
!insertmacro MUI_LANGUAGE "Vietnamese"
!insertmacro MUI_RESERVEFILE_LANGDLL

LangString CloseApp ${LANG_ENGLISH} "Exit Clash Phoenix from the system tray before continuing."
LangString CloseApp ${LANG_SIMPCHINESE} "请先从系统托盘退出 Clash Phoenix，然后继续。"
LangString CloseApp ${LANG_RUSSIAN} "Выйдите из Clash Phoenix через системный трей, чтобы продолжить."
LangString CloseApp ${LANG_VIETNAMESE} "Thoát Clash Phoenix từ khay hệ thống trước khi tiếp tục."
LangString Repair ${LANG_ENGLISH} "Open Clash Phoenix settings to repair the system service."
LangString Repair ${LANG_SIMPCHINESE} "请打开 Clash Phoenix 设置以修复系统服务。"
LangString Repair ${LANG_RUSSIAN} "Откройте настройки Clash Phoenix для восстановления службы."
LangString Repair ${LANG_VIETNAMESE} "Mở cài đặt Clash Phoenix để sửa dịch vụ hệ thống."
LangString RunAgain ${LANG_ENGLISH} "The update is installed, but the old service shared with Clash Verge could not be removed. Run this installer again to retry."
LangString RunAgain ${LANG_SIMPCHINESE} "更新已安装，但未能移除与 Clash Verge 共用的旧服务。请重新运行此安装程序以重试。"
LangString RunAgain ${LANG_RUSSIAN} "Обновление установлено, но старую службу, общую с Clash Verge, удалить не удалось. Запустите установщик ещё раз."
LangString RunAgain ${LANG_VIETNAMESE} "Đã cài đặt bản cập nhật, nhưng không thể gỡ dịch vụ cũ dùng chung với Clash Verge. Hãy chạy lại trình cài đặt này."
Function .onInit
  ${IfNot} ${AtLeastWin10}
    MessageBox MB_OK|MB_ICONSTOP "Clash Phoenix requires Windows 10 or later." /SD IDOK
    Abort
  ${EndIf}
  !if "${ARCH}" != "ia32"
    ${IfNot} ${RunningX64}
      Abort
    ${EndIf}
    SetRegView 64
  !endif
  SetShellVarContext all
  ${GetParameters} $R0
  ClearErrors
  ${GetOptions} $R0 "/P" $R1
  ${IfNot} ${Errors}
    SetSilent silent
  ${EndIf}
  ClearErrors
  ${GetOptions} $R0 "/UPDATE" $R1
  ${IfNot} ${Errors}
    StrCpy $IsUpdate 1
  ${EndIf}
  ClearErrors
  ${GetOptions} $R0 "/R" $R1
  ${IfNot} ${Errors}
    StrCpy $RestartAfter 1
  ${EndIf}
  ClearErrors
  ${GetOptions} $R0 "/LANG=" $R1
  ${IfNot} ${Errors}
    StrCpy $LANGUAGE $R1
  ${ElseIfNot} ${Silent}
    !insertmacro MUI_LANGDLL_DISPLAY
  ${EndIf}
FunctionEnd

Function LaunchPhoenix
  ; Delegate launch to the user's desktop rather than running the UI elevated.
  Exec '"$WINDIR\explorer.exe" "$INSTDIR\clash-phoenix.exe"'
FunctionEnd

Function un.onInit
  !if "${ARCH}" != "ia32"
    SetRegView 64
  !endif
  SetShellVarContext all
  !insertmacro MUI_UNGETLANGUAGE
FunctionEnd

!macro RequireClosed
  StrCpy $2 0
  waitForExit:
    IfFileExists "$INSTDIR\clash-phoenix.exe" 0 readyToInstall
    System::Call 'kernel32::CreateFileW(w "$INSTDIR\clash-phoenix.exe", i 0x40000000, i 0, p 0, i 3, i 0, p 0) p.r0'
    ${If} $0 != -1
      System::Call 'kernel32::CloseHandle(p r0)'
      Goto readyToInstall
    ${EndIf}
    IntOp $2 $2 + 1
    IntCmp $2 40 promptClose 0 promptClose
    Sleep 200
    Goto waitForExit
  promptClose:
    MessageBox MB_RETRYCANCEL|MB_ICONEXCLAMATION "$(CloseApp)" /SD IDCANCEL IDRETRY waitForExit
    Abort
  readyToInstall:
!macroend

!macro RegisterScheme scheme
  WriteRegStr HKLM "Software\Classes\${scheme}" "" "URL:Clash Phoenix"
  WriteRegStr HKLM "Software\Classes\${scheme}" "URL Protocol" ""
  WriteRegStr HKLM "Software\Classes\${scheme}\DefaultIcon" "" '"$INSTDIR\clash-phoenix.exe",0'
  WriteRegStr HKLM "Software\Classes\${scheme}\shell\open\command" "" '"$INSTDIR\clash-phoenix.exe" "%1"'
!macroend

!macro RemoveScheme root scheme
  ReadRegStr $0 ${root} "Software\Classes\${scheme}\shell\open\command" ""
  ${If} $0 == '"$INSTDIR\clash-phoenix.exe" "%1"'
    DeleteRegKey ${root} "Software\Classes\${scheme}"
  ${EndIf}
!macroend

; Another copy of Phoenix may own the task, so remove it only while it starts this one.
!macro RemoveLogonTask name
  nsExec::ExecToStack '"$SYSDIR\cmd.exe" /D /S /C ""$SYSDIR\schtasks.exe" /Query /TN "${name}" /XML | "$SYSDIR\find.exe" /I "$INSTDIR\clash-phoenix.exe""'
  Pop $0
  Pop $2
  ${If} $0 == 0
    nsExec::ExecToLog '"$SYSDIR\schtasks.exe" /Delete /F /TN "${name}"'
    Pop $0
  ${EndIf}
!macroend

Section "Clash Phoenix"
  !insertmacro RequireClosed
  ${If} ${FileExists} "$INSTDIR\clash-phoenix.exe"
    StrCpy $PreviousPhoenix 1
  ${EndIf}
  SetOutPath "$INSTDIR"
  File "${STAGE}\clash-phoenix.exe"
  File "${STAGE}\phoenix-mihomo.exe"
  SetOutPath "$INSTDIR\resources\licenses"
  File "/oname=Clash-Phoenix.txt" "${ASSETS}\..\LICENSE"
  File "/oname=Maple-Mono.txt" "${ASSETS}\assets\fonts\MapleMono-LICENSE.txt"
  File "/oname=Material-Icons.txt" "${ASSETS}\assets\material\LICENSE"
  SetOutPath "$INSTDIR\resources"
  File "${STAGE}\resources\ASN.mmdb"
  File "${STAGE}\resources\Country.mmdb"
  File "${STAGE}\resources\geoip.dat"
  File "${STAGE}\resources\geosite.dat"
  File "${STAGE}\resources\enableLoopback.exe"
  File "${STAGE}\resources\clash-phoenix-service.exe"
  File "${STAGE}\resources\clash-phoenix-service-install.exe"
  File "${STAGE}\resources\clash-phoenix-service-uninstall.exe"
  SetOutPath "$INSTDIR"
  ${If} $PreviousPhoenix == 1
    nsExec::ExecToLog '"$INSTDIR\resources\clash-phoenix-service-install.exe" --upgrade-service --install-core "$INSTDIR\phoenix-mihomo.exe" --sha256 "${MIHOMO_SHA256}"'
    Pop $0
    ${If} $0 == 0
      ; Without an owner record this file is the only evidence for a migration retry.
      Delete /REBOOTOK "$INSTDIR\resources\clash-verge-service.exe"
    ${ElseIf} $0 == 3
      MessageBox MB_OK|MB_ICONEXCLAMATION "$(RunAgain)" /SD IDOK
      SetErrorLevel 2
    ${Else}
      MessageBox MB_OK|MB_ICONEXCLAMATION "$(Repair)" /SD IDOK
      SetErrorLevel 2
    ${EndIf}

    Delete /REBOOTOK "$INSTDIR\verge-mihomo.exe"
    Delete /REBOOTOK "$INSTDIR\resources\clash-verge-service-install.exe"
    Delete /REBOOTOK "$INSTDIR\resources\clash-verge-service-uninstall.exe"
  ${EndIf}

  ReadRegStr $0 HKCR "clash\shell\open\command" ""
  ${If} $0 == ""
    !insertmacro RegisterScheme "clash"
  ${EndIf}
  !insertmacro RegisterScheme "clash-phoenix"
  WriteUninstaller "$INSTDIR\uninstall.exe"
  WriteRegStr HKLM "${UNINSTALL_KEY}" "DisplayName" "${PRODUCT}"
  WriteRegStr HKLM "${UNINSTALL_KEY}" "DisplayVersion" "${VERSION}"
  WriteRegStr HKLM "${UNINSTALL_KEY}" "Publisher" "Clash Phoenix"
  WriteRegStr HKLM "${UNINSTALL_KEY}" "DisplayIcon" '"$INSTDIR\clash-phoenix.exe",0'
  WriteRegStr HKLM "${UNINSTALL_KEY}" "InstallLocation" "$INSTDIR"
  WriteRegStr HKLM "${UNINSTALL_KEY}" "UninstallString" '"$INSTDIR\uninstall.exe"'
  WriteRegDWORD HKLM "${UNINSTALL_KEY}" "NoModify" 1
  WriteRegDWORD HKLM "${UNINSTALL_KEY}" "NoRepair" 1
  ${GetSize} "$INSTDIR" "/S=0K" $0 $1 $2
  WriteRegDWORD HKLM "${UNINSTALL_KEY}" "EstimatedSize" $0
  CreateShortcut "$SMPROGRAMS\Clash Phoenix.lnk" "$INSTDIR\clash-phoenix.exe"
  ${If} $IsUpdate != 1
    CreateShortcut "$DESKTOP\Clash Phoenix.lnk" "$INSTDIR\clash-phoenix.exe"
  ${EndIf}
SectionEnd

Function .onInstSuccess
  ${If} $RestartAfter == 1
    Call LaunchPhoenix
  ${EndIf}
FunctionEnd

Section "Uninstall"
  !insertmacro RequireClosed
  ReadRegDWORD $0 HKLM "${SERVICE_KEY}" "Start"
  ${If} $0 != ""
    nsExec::ExecToLog '"$INSTDIR\resources\clash-phoenix-service-uninstall.exe"'
    Pop $0
    ${If} $0 != 0
      Abort
    ${EndIf}
  ${EndIf}
  !insertmacro RemoveScheme HKLM "clash"
  !insertmacro RemoveScheme HKLM "clash-phoenix"
  !insertmacro RemoveScheme HKCU "clash"
  !insertmacro RemoveScheme HKCU "clash-phoenix"
  !insertmacro RemoveLogonTask "Clash Phoenix"
  !insertmacro RemoveLogonTask "Clash Phoenix (Admin)"
  ReadRegStr $0 HKCU "Software\Microsoft\Windows\CurrentVersion\Run" "Clash Phoenix Auto Launch"
  ${If} $0 == '"$INSTDIR\clash-phoenix.exe"'
    DeleteRegValue HKCU "Software\Microsoft\Windows\CurrentVersion\Run" "Clash Phoenix Auto Launch"
  ${EndIf}
  DeleteRegKey HKLM "${UNINSTALL_KEY}"
  Delete "$SMPROGRAMS\Clash Phoenix.lnk"
  Delete "$DESKTOP\Clash Phoenix.lnk"
  Delete "$INSTDIR\clash-phoenix.exe"
  Delete "$INSTDIR\phoenix-mihomo.exe"
  Delete "$INSTDIR\resources\licenses\Clash-Phoenix.txt"
  Delete "$INSTDIR\resources\licenses\Maple-Mono.txt"
  Delete "$INSTDIR\resources\licenses\Material-Icons.txt"
  RMDir "$INSTDIR\resources\licenses"
  Delete "$INSTDIR\resources\ASN.mmdb"
  Delete "$INSTDIR\resources\Country.mmdb"
  Delete "$INSTDIR\resources\geoip.dat"
  Delete "$INSTDIR\resources\geosite.dat"
  Delete "$INSTDIR\resources\enableLoopback.exe"
  Delete "$INSTDIR\resources\clash-phoenix-service.exe"
  Delete "$INSTDIR\resources\clash-phoenix-service-install.exe"
  Delete "$INSTDIR\resources\clash-phoenix-service-uninstall.exe"
  Delete /REBOOTOK "$INSTDIR\resources\clash-verge-service.exe"
  RMDir "$INSTDIR\resources"
  Delete "$INSTDIR\uninstall.exe"
  RMDir "$INSTDIR"
SectionEnd
