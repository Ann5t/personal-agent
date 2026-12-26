#Requires -Version 7.4
# Build a compact ARM64 APK and the universal APK from the same two binaries.
[CmdletBinding()]
param(
    [Parameter(Mandatory)][string]$OutputDirectory,
    [Parameter(Mandatory)][string]$Font,
    [Parameter(Mandatory)][string]$Notices,
    [string]$SigningDirectory = (Join-Path $env:LOCALAPPDATA 'PersonalAgentSigning'),
    [switch]$Unsigned
)
$ErrorActionPreference = 'Stop'
$PSNativeCommandUseErrorActionPreference = $true
$repo = (Resolve-Path -LiteralPath "$PSScriptRoot/../..").Path
$src = Join-Path $repo 'apps/slint'
$hostFiles = Join-Path $repo 'prototypes/slint-lab/android'
$fontPath = (Resolve-Path -LiteralPath $Font).Path
$noticePath = (Resolve-Path -LiteralPath $Notices).Path
if ((Get-FileHash -LiteralPath $fontPath).Hash -ne 'A3041811A78C361B1DE50F953C805E0244951C21C5BD412F7232EF0D899AF0DA') {
    throw 'Use the pinned Noto Sans SC font from the preview build instructions.'
}
if (!$env:ANDROID_HOME -or !$env:JAVA_HOME) {throw 'Set ANDROID_HOME and JAVA_HOME first.'}
$ndk = if ($env:ANDROID_NDK_HOME) {$env:ANDROID_NDK_HOME} else {Join-Path $env:ANDROID_HOME 'ndk/30.0.16248370'}
$llvm = "$ndk/toolchains/llvm/prebuilt/windows-x86_64/bin"
$sdk = "$env:ANDROID_HOME/platforms/android-35/android.jar"
$env:Path = "$env:JAVA_HOME/bin;$llvm;$env:ANDROID_HOME/build-tools/35.0.0;$env:Path"
$env:READING_FONT = $fontPath
if (!$env:CARGO_TARGET_DIR) {$env:CARGO_TARGET_DIR = "$src/target"}
$env:CARGO_TARGET_DIR = [IO.Path]::GetFullPath($env:CARGO_TARGET_DIR)
$folder = [IO.Directory]::CreateDirectory($OutputDirectory).FullName
$work = [IO.Directory]::CreateDirectory((Join-Path $env:CARGO_TARGET_DIR ("mobile-" + [Guid]::NewGuid()))).FullName
$manifest = "$src/android/AndroidManifest.xml"
$xml = [xml](Get-Content -LiteralPath $manifest -Raw -Encoding utf8)
$version = $xml.manifest.versionName
if ($xml.manifest.package -ne 'io.github.ann5t.personalagent.preview' -or
    $version -notmatch '^\d+\.\d+\.\d+-preview\.\d+$' -or
    (Get-Content -LiteralPath "$src/Cargo.toml" -Raw) -notmatch ('(?m)^version = "' + [regex]::Escape($version) + '"')) {
    throw 'Wrong preview identity or version.'
}
$suffix = if ($Unsigned) {'-unsigned.apk'} else {'.apk'}
$packages = [ordered]@{'android-arm64' = 'lib/arm64-v8a'; 'android' = 'lib'}
foreach ($variant in $packages.Keys) {
    if (Test-Path -LiteralPath (Join-Path $folder "personal-agent-$version-$variant$suffix")) {
        throw 'Output already exists.'
    }
}
$store = Join-Path $SigningDirectory 'android.p12'
$wrap = Join-Path $SigningDirectory 'password.xml'
if (!$Unsigned -and (!(Test-Path -LiteralPath $store -PathType Leaf) -or !(Test-Path -LiteralPath $wrap -PathType Leaf))) {
    throw 'Missing product signing identity. Use -Unsigned to build your own copy.'
}

Push-Location -LiteralPath $repo
try {
    foreach ($abi in 'arm64-v8a','x86_64') {
        $arch = if ($abi -eq 'arm64-v8a') {'aarch64'} else {'x86_64'}
        $target = "$arch-linux-android"
        $id = $target.Replace('-','_')
        [Environment]::SetEnvironmentVariable("CC_$id", "$llvm/clang.exe")
        [Environment]::SetEnvironmentVariable("CFLAGS_$id", "--target=$($target)26")
        [Environment]::SetEnvironmentVariable("AR_$id", "$llvm/llvm-ar.exe")
        [Environment]::SetEnvironmentVariable("CARGO_TARGET_$($id.ToUpperInvariant())_LINKER", "$llvm/clang.exe")
        cargo rustc --manifest-path "$src/Cargo.toml" --locked --release --lib --target $target -- -C "link-arg=--target=$($target)26" -C link-arg=-Wl,-z,max-page-size=16384
        $lib = [IO.Directory]::CreateDirectory("$work/lib/$abi").FullName
        Copy-Item -LiteralPath "$env:CARGO_TARGET_DIR/$target/release/libreading.so" -Destination $lib
        llvm-strip.exe --strip-unneeded "$lib/libreading.so"
    }
    Set-Location -LiteralPath $work
    New-Item -ItemType Directory -Path classes,assets | Out-Null
    # aapt2 on Windows can fail on absolute paths with non-ASCII characters.
    Copy-Item -LiteralPath "$src/android/res" -Destination res -Recurse
    Copy-Item -LiteralPath $manifest,"$hostFiles/Reader.java","$src/android/ChatActivity.java","$src/android/Alerts.java","$src/android/Export.java" -Destination .
    aapt2.exe compile --dir res -o compiled.zip
    aapt2.exe link -I $sdk -o app.apk --manifest AndroidManifest.xml --custom-package lab.pa --java generated compiled.zip
    javac -encoding UTF-8 --release 11 -classpath $sdk -d classes Reader.java ChatActivity.java Alerts.java Export.java generated/lab/pa/R.java
    jar cf classes.jar -C classes .
    d8.bat --release --lib $sdk --min-api 26 --output . classes.jar
    Copy-Item -LiteralPath "$repo/LICENSE","$repo/COPYING","$repo/tools/notices/preview/OFL.txt" -Destination assets
    Copy-Item -LiteralPath $noticePath -Destination assets/THIRD-PARTY.txt
    jar uf app.apk classes.dex assets
    foreach ($variant in $packages.Keys) {
        $destination = Join-Path $folder "personal-agent-$version-$variant$suffix"
        $native = $packages[$variant]
        Copy-Item -LiteralPath app.apk -Destination "$variant.apk"
        jar uf "$variant.apk" "$native"
        zipalign.exe -f -P 16 4 "$variant.apk" "$variant-aligned.apk"
        if (!$Unsigned) {
            try {
                $env:PA_SIGN_PASSWORD = [System.Net.NetworkCredential]::new('local',(Import-Clixml -LiteralPath $wrap)).Password
                apksigner.bat sign --ks $store --ks-key-alias personal-agent --ks-pass env:PA_SIGN_PASSWORD --out "$variant-signed.apk" "$variant-aligned.apk"
            } finally {
                $env:PA_SIGN_PASSWORD = $null
            }
            $certificate = apksigner.bat verify --verbose --print-certs "$variant-signed.apk"
            if (($certificate -join [Environment]::NewLine) -notmatch '(?i)Signer #1 certificate SHA-256 digest: 14bb66e256103da24ef45329e6502acfa2cabf3857b031703ec8eba2cbe3bacf') {
                throw 'Unexpected APK signer.'
            }
        }
        $result = if ($Unsigned) {"$variant-aligned.apk"} else {"$variant-signed.apk"}
        zipalign.exe -c -P 16 4 $result
        [IO.File]::Copy((Join-Path $work $result),$destination)
        Write-Output $destination
    }
} finally {
    Pop-Location
}
