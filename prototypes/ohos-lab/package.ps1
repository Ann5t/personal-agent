# Use a private, generated copy of the signed experimental project; never
# import its credentials or build-profile.json5 into this repository.
[CmdletBinding()]
param(
    [Parameter(Mandatory)][string]$ProjectDirectory,
    [string]$DevEco = 'C:\Program Files\Huawei\DevEco Studio',
    [switch]$Connected,
    [switch]$GeometrySample
)
$ErrorActionPreference = 'Stop'
$PSNativeCommandUseErrorActionPreference = $true
$dest = (Resolve-Path -LiteralPath $ProjectDirectory).Path
$source = (Resolve-Path -LiteralPath $PSScriptRoot).Path
$main = 'entry/src/main'
$manifest = "$dest/$main/module.json5"
$bundle = (Get-Content -Raw -LiteralPath "$dest/AppScope/app.json5" | ConvertFrom-Json).app.bundleName
if ($dest -eq $source -or $bundle -ne 'org.personalagent.readingprobe') {
    throw 'Use a separate PAHarmonyLab build directory only.'
}
if ($Connected -and $GeometrySample) { throw 'Geometry capture requires offline synthetic data.' }
& "$source/../ohos-native/build.ps1" -DevEco $DevEco -OutputDirectory "$dest/entry/libs/arm64-v8a" -Connected:$Connected -GeometrySample:$GeometrySample
foreach ($file in 'ets/pages/Index.ets','ets/pages/Edges.ets','ets/pages/Keyboard.ets','ets/pages/Touch.ets','ets/entryability/EntryAbility.ets','ets/entryability/Alerts.ets','cpp/types/libpachat/Index.d.ts') {
    Copy-Item -LiteralPath "$source/$main/$file" -Destination "$dest/$main/$file"
}
$module = Get-Content -Raw -LiteralPath "$source/$main/module.json5" | ConvertFrom-Json
if ($Connected) {
    $module.module | Add-Member -MemberType NoteProperty -Name requestPermissions -Value @(@{name='ohos.permission.INTERNET'})
}
$module | ConvertTo-Json -Depth 20 | Set-Content -Encoding utf8NoBOM -LiteralPath $manifest
$env:JAVA_HOME = "$DevEco/jbr"
$env:DEVECO_SDK_HOME = "$DevEco/sdk"
$env:Path = "$DevEco/tools/node;$DevEco/tools/ohpm/bin;$DevEco/tools/hvigor/bin;$env:JAVA_HOME/bin;$DevEco/sdk/default/openharmony/native/llvm/bin;$env:Path"
Push-Location -LiteralPath $dest
try {
    & hvigorw.bat --mode module -p product=default -p module=entry@default -p buildMode=debug assembleHap --no-daemon
} finally {
    Pop-Location
}
