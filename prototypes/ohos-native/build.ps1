# Native library only. No signing, installation or network registration.
[CmdletBinding()]
param(
    [string]$DevEco = 'C:\Program Files\Huawei\DevEco Studio',
    [string]$OutputDirectory = "$PSScriptRoot/../ohos-lab/entry/libs/arm64-v8a",
    [switch]$Connected,
    [switch]$GeometrySample
)
$ErrorActionPreference = 'Stop'
if ($Connected -and $GeometrySample) { throw "Geometry capture is only available with synthetic messages." }
$PSNativeCommandUseErrorActionPreference = $true
$root = (Resolve-Path "$PSScriptRoot/../..").Path
$native = (Resolve-Path "$DevEco/sdk/default/openharmony/native").Path
$clang = Join-Path $native 'llvm/bin/clang.exe'
$target = (New-Item -ItemType Directory -Force -Path "$root/target/slint").FullName
$dest = (New-Item -ItemType Directory -Force -Path $OutputDirectory).FullName
# The Windows OHOS linker does not reliably handle a non-ASCII response file path.
# Only the build cache gets a temporary junction. Never copy or rewrite Rust sources.
$aliasPath = Join-Path ([IO.Path]::GetTempPath()) ("pa-hap-" + [guid]::NewGuid())
$prior = @{}
$vars = @{
    PATH = "$native/llvm/bin;$env:PATH"
    CC_SHELL_ESCAPED_FLAGS = "1"
    CC_aarch64_unknown_linux_ohos = $clang
    AR_aarch64_unknown_linux_ohos = "$native/llvm/bin/llvm-ar.exe"
    CFLAGS_aarch64_unknown_linux_ohos = "--target=aarch64-linux-ohos --sysroot=`"$native/sysroot`""
    CARGO_TARGET_DIR = $aliasPath
    TMP = $aliasPath
    TEMP = $aliasPath
    TMPDIR = $aliasPath
    OH_CC = $clang
    OH_ORIG = $target
    OH_ALIAS = $aliasPath
}
New-Item -ItemType Junction -Path $aliasPath -Target $target | Out-Null
try {
    foreach ($key in $vars.Keys) {
        $prior[$key] = [Environment]::GetEnvironmentVariable($key, 'Process')
        [Environment]::SetEnvironmentVariable($key, $vars[$key], 'Process')
    }
    rustc "$PSScriptRoot/adapter.rs" -o "$aliasPath/pa-link.exe"
    $cargoArgs = @('rustc', '--lib', '--locked', '--release')
    if (-not $Connected) { $cargoArgs += @('--features', 'surface-lab') }
    $cargoArgs += @('--target', 'aarch64-unknown-linux-ohos', '--manifest-path', "$root/apps/slint/Cargo.toml",
        '--', '-C', "linker=$aliasPath/pa-link.exe", '-C', 'link-arg=--target=aarch64-linux-ohos',
        '-C', "link-arg=--sysroot=$native/sysroot")
    cargo @cargoArgs
    $arch = @('--target=aarch64-linux-ohos', "--sysroot=$native/sysroot")
    $options = @('-Wall', '-Wextra', '-Werror', '-std=c11', '-fPIC', '-O2')
    if ($GeometrySample) { $options += '-DPA_GEOMETRY_SAMPLE' }
    Push-Location -LiteralPath $aliasPath
    try {
        & $clang @arch @options -c "$PSScriptRoot/bridge.c" -o pa-bridge.o
        & "$native/llvm/bin/llvm-strip.exe" -o libreading.so aarch64-unknown-linux-ohos/release/libreading.so
        & $clang @arch -shared "-Wl,--no-undefined" "-Wl,-soname,libpachat.so" -o libpachat.so pa-bridge.o -L. -lreading "-lace_napi.z" -lnative_window -lnative_buffer
        foreach ($lib in 'libreading.so','libpachat.so') {
            & "$native/llvm/bin/llvm-readelf.exe" -d $lib | Select-String 'NEEDED|SONAME'
            Copy-Item -LiteralPath $lib -Destination $dest
        }
    } finally { Pop-Location }
} finally {
    foreach ($key in $prior.Keys) {
        [Environment]::SetEnvironmentVariable($key, $prior[$key], 'Process')
    }
    $link = Get-Item -LiteralPath $aliasPath
    if ($link.LinkType -eq 'Junction' -and $link.Target -eq $target) {
        [IO.Directory]::Delete($aliasPath, $false)
    }
}
