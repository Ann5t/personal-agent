# Per-user preview. Each version has its own ownership marker and shortcut.
Unicode true
RequestExecutionLevel user
SetCompressor /SOLID lzma
CRCCheck force
!include "LogicLib.nsh"
!include "x64.nsh"
!include "FileFunc.nsh"
!include "${PAYLOAD}/contents.nsh"
!define BASE "$LOCALAPPDATA\Programs\PersonalAgent\Preview-${VERSION}"
!define MARK "io.github.ann5t.personalagent.preview.${VERSION}"
!define KEY "Software\Microsoft\Windows\CurrentVersion\Uninstall\${MARK}"
!define TITLE "Personal Agent 预览 ${VERSION}"
Name "${TITLE}"
Caption "${TITLE}"
OutFile "${OUTPUT}"
InstallDir "${BASE}"
Icon "${MARK_ICON}"
UninstallIcon "${MARK_ICON}"
AutoCloseWindow true
ShowInstDetails nevershow
ShowUninstDetails nevershow
BrandingText "Personal Agent"
Page instfiles
UninstPage instfiles
LoadLanguageFile "${NSISDIR}/Contrib/Language files/SimpChinese.nlf"
VIProductVersion "${NUMERIC_VERSION}"
VIAddVersionKey "ProductName" "Personal Agent"
VIAddVersionKey "FileDescription" "Personal Agent · Windows x64 安装程序"
VIAddVersionKey "FileVersion" "${VERSION}"
VIAddVersionKey "LegalCopyright" "Personal Agent"

Var Integrate
Var Existing

!macro Available name fail
  ${If} ${FileExists} "${name}"
    System::Call 'kernel32::CreateFileW(w "${name}", i 0x40000000, i 0, p 0, i 3, i 0, p 0) p.r0'
    ${If} $0 P= -1
        Goto ${fail}
    ${EndIf}
    System::Call 'kernel32::CloseHandle(p r0)'
  ${EndIf}
!macroend

Function .onInit
  SetShellVarContext current
  SetRegView 64
  ${IfNot} ${RunningX64}
    MessageBox MB_OK|MB_ICONSTOP "请在支持 x64 程序的 Windows 上安装。" /SD IDOK
    SetErrorLevel 11
    Abort
  ${EndIf}
  StrCpy $Integrate 0
  ; NSIS consumes a valid final /D=path even when the path contains spaces.
  ; A quoted "/D=..." is silently ignored by NSIS. Never let it fall back
  ; to a different installation or create unintended user shortcuts.
  ${GetParameters} $0
  ${If} $0 != ""
  ${AndIf} $0 != "/S"
    MessageBox MB_OK|MB_ICONSTOP "安装参数无效。指定安装位置时请把 /D=完整路径 放在最后，不加引号。" /SD IDOK
    SetErrorLevel 10
    Abort
  ${EndIf}
  ; An explicit /D= path outside the default is an isolated install.
  ${If} $INSTDIR == "${BASE}"
    StrCpy $Integrate 1
  ${EndIf}
  StrCpy $Existing 0
  IfFileExists "$INSTDIR\previous\*.*" occupied
  IfFileExists "$INSTDIR\previous" occupied
  IfFileExists "$INSTDIR\incoming\*.*" occupied
  IfFileExists "$INSTDIR\incoming" occupied
  IfFileExists "$INSTDIR\app\*.*" checkMarker
  IfFileExists "$INSTDIR\app" occupied fresh
  checkMarker:
  ReadINIStr $0 "$INSTDIR\app\install.ini" "Package" "Id"
  ${If} $0 != "${MARK}"
    Goto occupied
  ${EndIf}
  StrCpy $Existing 1
  MessageBox MB_OKCANCEL|MB_ICONINFORMATION "修复 ${TITLE} 并打开？$\r$\n$INSTDIR$\r$\n$\r$\n同一版的对话、配对和草稿会保留。" /SD IDOK IDOK check
  Abort
  fresh:
    ${If} $Integrate = 1
      StrCpy $1 "安装后自动打开，以后可从开始菜单启动。"
    ${Else}
      StrCpy $1 "仅安装到指定目录并打开，不创建快捷方式。"
    ${EndIf}
    MessageBox MB_OKCANCEL|MB_ICONINFORMATION "安装 ${TITLE}？$\r$\n$INSTDIR$\r$\n$\r$\n$1$\r$\n其他版本的资料不会带入。" /SD IDOK IDOK ready
    Abort
  check:
    !insertmacro Available "$INSTDIR\app\PersonalAgent.exe" busy
    !insertmacro Available "$INSTDIR\app\host\agent-chat-service.exe" busy
    Goto ready
  busy:
    MessageBox MB_RETRYCANCEL|MB_ICONEXCLAMATION "请在设置里暂停本机主服务，再退出这一版的个人助手，然后点「重试」。" /SD IDCANCEL IDRETRY check
    SetErrorLevel 13
    Abort
  occupied:
    MessageBox MB_OK|MB_ICONSTOP "目录已被占用或上次安装中断。已保留原文件。$\r$\n$INSTDIR" /SD IDOK
    SetErrorLevel 12
    Abort
  ready:
FunctionEnd

!macro RemoveKnown path
  !insertmacro RemoveContents "${path}"
  Delete "${path}\uninstall.exe"
  Delete "${path}\install.ini"
  RMDir "${path}"
!macroend

Section
  ClearErrors
  SetOutPath "$INSTDIR\incoming"
  IfErrors failed
  !insertmacro InstallContents
  SetOutPath "$INSTDIR\incoming"
  WriteUninstaller "$INSTDIR\incoming\uninstall.exe"
  WriteINIStr "$INSTDIR\incoming\install.ini" "Package" "Id" "${MARK}"
  WriteINIStr "$INSTDIR\incoming\install.ini" "Package" "Integrated" "$Integrate"
  IfErrors failed
  SetOutPath "$INSTDIR"
  ${If} $Existing = 1
    ClearErrors
    Rename "$INSTDIR\app" "$INSTDIR\previous"
    IfErrors failed
  ${EndIf}
  ClearErrors
  Rename "$INSTDIR\incoming" "$INSTDIR\app"
  ${If} ${Errors}
    ${If} $Existing = 1
      Rename "$INSTDIR\previous" "$INSTDIR\app"
    ${EndIf}
    Goto failed
  ${EndIf}
  ${If} $Existing = 1
    !insertmacro RemoveKnown "$INSTDIR\previous"
  ${EndIf}
  SetOutPath "$INSTDIR\app"
  ${If} $Integrate = 1
    ClearErrors
    CreateShortcut "$SMPROGRAMS\${TITLE}.lnk" "$INSTDIR\app\PersonalAgent.exe"
    WriteRegStr HKCU "${KEY}" "DisplayName" "${TITLE}"
    WriteRegStr HKCU "${KEY}" "DisplayVersion" "${VERSION}"
    WriteRegStr HKCU "${KEY}" "DisplayIcon" "$INSTDIR\app\PersonalAgent.exe"
    WriteRegStr HKCU "${KEY}" "InstallLocation" "$INSTDIR\app"
    WriteRegStr HKCU "${KEY}" "UninstallString" '"$INSTDIR\app\uninstall.exe"'
    WriteRegDWORD HKCU "${KEY}" "NoModify" 1
    WriteRegDWORD HKCU "${KEY}" "NoRepair" 1
    ${If} ${Errors}
      MessageBox MB_OK|MB_ICONEXCLAMATION "无法创建开始菜单或卸载项。可以从 $INSTDIR\app 打开。" /SD IDOK
      SetErrorLevel 14
    ${EndIf}
  ${EndIf}
  IfSilent done
  System::Call 'kernel32::SetEnvironmentVariableW(w "PA_SETUP_ARCHIVES", w "$EXEDIR")'
  ClearErrors
  Exec '"$INSTDIR\app\PersonalAgent.exe"'
  ${If} ${Errors}
    MessageBox MB_OK|MB_ICONEXCLAMATION "安装已完成，未能打开窗口。请从以下位置启动。$\r$\n$INSTDIR\app\PersonalAgent.exe"
    SetErrorLevel 15
  ${EndIf}
  Goto done
  failed:
    SetOutPath "$TEMP"
    !insertmacro RemoveKnown "$INSTDIR\incoming"
    MessageBox MB_OK|MB_ICONSTOP "未能完成安装。请退出正在使用的程序并检查磁盘空间。资料会保留。" /SD IDOK
    SetErrorLevel 13
    Abort
  done:
SectionEnd

Section "Uninstall"
  SetShellVarContext current
  SetRegView 64
  ReadINIStr $0 "$INSTDIR\install.ini" "Package" "Id"
  ${If} $0 != "${MARK}"
    SetErrorLevel 12
    Abort
  ${EndIf}
  MessageBox MB_OKCANCEL|MB_ICONQUESTION "卸载 ${TITLE}？$\r$\n本机对话、设置、登录和按需下载的运行组件会保留。" /SD IDOK IDOK check
  Abort
  check:
    !insertmacro Available "$INSTDIR\PersonalAgent.exe" busy
    !insertmacro Available "$INSTDIR\host\agent-chat-service.exe" busy
    Goto ready
  busy:
    MessageBox MB_RETRYCANCEL|MB_ICONEXCLAMATION "请在设置里暂停本机主服务，再退出这一版的个人助手，然后点「重试」。" /SD IDCANCEL IDRETRY check
    SetErrorLevel 13
    Abort
  ready:
  SetOutPath "$TEMP"
  ReadINIStr $0 "$INSTDIR\install.ini" "Package" "Integrated"
  ${If} $0 = 1
  ${AndIf} $INSTDIR == "${BASE}\app"
    Delete "$SMPROGRAMS\${TITLE}.lnk"
    DeleteRegKey HKCU "${KEY}"
  ${EndIf}
  GetFullPathName $1 "$INSTDIR\.."
  !insertmacro RemoveKnown "$INSTDIR"
  RMDir "$1"
SectionEnd
