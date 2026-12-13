# -*- coding: utf-8 -*-
Unicode true
RequestExecutionLevel user
SetCompressor zlib
CRCCheck force
!include "LogicLib.nsh"
!include "FileFunc.nsh"
!include "x64.nsh"
!include "${PAYLOAD}/runtime.nsh"

!define BASE "$LOCALAPPDATA\Programs\PersonalAgent"
!define KEY "Software\Microsoft\Windows\CurrentVersion\Uninstall\io.github.ann5t.personalagent"
!define MARK "io.github.ann5t.personalagent"
!define TITLE "个人助手"
Name "${TITLE} ${VERSION}"
Caption "${TITLE} · ${VERSION}"
OutFile "${OUTPUT}"
InstallDir "${BASE}"
Icon "${MARK_ICON}"
UninstallIcon "${MARK_ICON}"
AutoCloseWindow true
ShowInstDetails nevershow
ShowUninstDetails nevershow
BrandingText "${TITLE}"
Page instfiles
UninstPage instfiles
LoadLanguageFile "${NSISDIR}/Contrib/Language files/SimpChinese.nlf"
VIProductVersion "${VERSION}.0"
VIAddVersionKey "ProductName" "${TITLE}"
VIAddVersionKey "FileDescription" "${TITLE}安装程序 (${ARCH})"
VIAddVersionKey "FileVersion" "${VERSION}"
VIAddVersionKey "LegalCopyright" "Personal Agent"

Var Upgrade
Var Integrate

Function .onInit
  SetShellVarContext current
  SetRegView 64
!if "${ARCH}" == "arm64"
  ${IfNot} ${IsNativeARM64}
    MessageBox MB_OK|MB_ICONSTOP "这台电脑需要 Windows x64 安装包。" /SD IDOK
    SetErrorLevel 11
    Abort
  ${EndIf}
!else
  ${IfNot} ${IsNativeAMD64}
    MessageBox MB_OK|MB_ICONSTOP "请下载与这台电脑匹配的版本。ARM 电脑请使用 ARM64 安装包。" /SD IDOK
    SetErrorLevel 11
    Abort
  ${EndIf}
!endif
  StrCpy $Integrate 0
  ; /S /D=<path> extracts an isolated copy without altering the user's desktop.
  ${If} $INSTDIR == "${BASE}"
    StrCpy $Integrate 1
  ${EndIf}
  StrCpy $Upgrade 0
  ${If} ${FileExists} "$INSTDIR\app\*.*"
    ReadINIStr $0 "$INSTDIR\app\install.ini" "Package" "Id"
    ${If} $0 != "${MARK}"
      Goto occupied
    ${EndIf}
    StrCpy $Upgrade 1
    ${If} ${FileExists} "$INSTDIR\app\personal-agent.exe"
      ; File scanning can hold the image briefly even after the process exited.
      StrCpy $2 16
      ${GetParameters} $1
      ClearErrors
      ${GetOptions} $1 "/FROMAPP" $0
      ${IfNot} ${Errors}
        StrCpy $2 60
      ${EndIf}
      ClearErrors
      checkRunning:
      ; Request exclusive access without changing the existing executable.
      System::Call 'kernel32::CreateFileW(w "$INSTDIR\app\personal-agent.exe", i 0x40000000, i 0, p 0, i 3, i 0, p 0) p.r0'
      ${If} $0 P= -1
        ${If} $2 > 0
          IntOp $2 $2 - 1
          Sleep 150
          Goto checkRunning
        ${EndIf}
        MessageBox MB_RETRYCANCEL|MB_ICONSTOP "请退出个人助手，再点“重试”。对话和资料会保留。" /SD IDCANCEL IDRETRY checkRunning
        SetErrorLevel 13
        Abort
      ${EndIf}
      System::Call 'kernel32::CloseHandle(p r0)'
    ${EndIf}
  ${EndIf}
  IfFileExists "$INSTDIR\previous\*.*" occupied
  IfFileExists "$INSTDIR\incoming\*.*" occupied
  ${If} $Upgrade = 1
    MessageBox MB_OKCANCEL|MB_ICONINFORMATION "将个人助手更新到 ${VERSION} 并打开。$\r$\n设置、对话和资料会保留。" /SD IDOK IDOK ready
  ${Else}
    MessageBox MB_OKCANCEL|MB_ICONINFORMATION "为当前用户安装个人助手 ${VERSION} 并打开。$\r$\n以后可以从开始菜单启动。" /SD IDOK IDOK ready
  ${EndIf}
  Abort
  occupied:
    MessageBox MB_OK|MB_ICONSTOP "安装目录有其他文件或上次安装尚未完成。请检查 $INSTDIR，原文件已保留。" /SD IDOK
    SetErrorLevel 12
    Abort
  ready:
FunctionEnd

!macro RemoveKnown dir
  !insertmacro RemoveRuntime "${dir}"
  Delete "${dir}\personal-agent.exe"
!if "${ARCH}" == "arm64"
  Delete "${dir}\WebView2Loader.dll"
!endif
  Delete "${dir}\THIRD-PARTY.txt"
  Delete "${dir}\uninstall.exe"
  Delete "${dir}\install.ini"
  RMDir "${dir}"
!macroend

Section
  ClearErrors
  SetOutPath "$INSTDIR\incoming"
  IfErrors fail
  File "${PAYLOAD}/personal-agent.exe"
!if "${ARCH}" == "arm64"
  File "${PAYLOAD}/WebView2Loader.dll"
!endif
  File "${PAYLOAD}/THIRD-PARTY.txt"
  SetOutPath "$INSTDIR\incoming\runtime"
  File "${PAYLOAD}/runtime/*"
  SetOutPath "$INSTDIR\incoming"
  WriteUninstaller "$INSTDIR\incoming\uninstall.exe"
  WriteINIStr "$INSTDIR\incoming\install.ini" "Package" "Id" "${MARK}"
  WriteINIStr "$INSTDIR\incoming\install.ini" "Package" "Desktop" "$Integrate"
  IfErrors fail
  SetOutPath "$INSTDIR"
  ${If} $Upgrade = 1
    StrCpy $2 16
    replaceReady:
    ClearErrors
    Rename "$INSTDIR\app" "$INSTDIR\previous"
    ${If} ${Errors}
      IntOp $2 $2 - 1
      IntCmp $2 0 fail fail
      Sleep 150
      Goto replaceReady
    ${EndIf}
  ${EndIf}
  ClearErrors
  Rename "$INSTDIR\incoming" "$INSTDIR\app"
  ${If} ${Errors}
    ${If} $Upgrade = 1
      Rename "$INSTDIR\previous" "$INSTDIR\app"
    ${EndIf}
    Goto fail
  ${EndIf}
  ${If} $Upgrade = 1
    !insertmacro RemoveKnown "$INSTDIR\previous"
  ${EndIf}
  SetOutPath "$INSTDIR\app"
  ${If} $Integrate = 1
    ClearErrors
    CreateShortcut "$SMPROGRAMS\${TITLE}.lnk" "$INSTDIR\app\personal-agent.exe"
    WriteRegStr HKCU "${KEY}" "DisplayName" "${TITLE}"
    WriteRegStr HKCU "${KEY}" "DisplayVersion" "${VERSION}"
    WriteRegStr HKCU "${KEY}" "DisplayIcon" "$INSTDIR\app\personal-agent.exe"
    WriteRegStr HKCU "${KEY}" "InstallLocation" "$INSTDIR\app"
    WriteRegStr HKCU "${KEY}" "UninstallString" '"$INSTDIR\app\uninstall.exe"'
    WriteRegDWORD HKCU "${KEY}" "NoModify" 1
    WriteRegDWORD HKCU "${KEY}" "NoRepair" 1
    ${If} ${Errors}
      MessageBox MB_OK|MB_ICONEXCLAMATION "未能完成开始菜单或卸载项注册。请从 $INSTDIR\app 打开。" /SD IDOK
      SetErrorLevel 14
    ${EndIf}
  ${EndIf}
  IfSilent done
  Exec '"$INSTDIR\app\personal-agent.exe"'
  Goto done
  fail:
    SetOutPath "$TEMP"
    !insertmacro RemoveKnown "$INSTDIR\incoming"
    MessageBox MB_OK|MB_ICONSTOP "未能更新程序。请退出个人助手，确认磁盘空间后重试。对话和资料未更改。" /SD IDOK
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
  MessageBox MB_OKCANCEL|MB_ICONQUESTION "要卸载个人助手吗？本机资料、对话和设置会保留。" /SD IDOK IDOK +2
  Abort
  SetOutPath "$TEMP"
  StrCpy $2 16
  removeReady:
  ClearErrors
  Delete "$INSTDIR\personal-agent.exe"
  ${If} ${Errors}
    ${If} $2 > 0
      IntOp $2 $2 - 1
      Sleep 150
      Goto removeReady
    ${EndIf}
    MessageBox MB_OK|MB_ICONSTOP "请先退出个人助手再卸载。" /SD IDOK
    SetErrorLevel 13
    Abort
  ${EndIf}
  ReadINIStr $0 "$INSTDIR\install.ini" "Package" "Desktop"
  ${If} $0 = 1
  ${AndIf} $INSTDIR == "${BASE}\app"
    Delete "$SMPROGRAMS\${TITLE}.lnk"
    DeleteRegKey HKCU "${KEY}"
  ${EndIf}
  GetFullPathName $1 "$INSTDIR\.."
  !insertmacro RemoveKnown "$INSTDIR"
  RMDir "$1"
SectionEnd
