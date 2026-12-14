#Requires -Version 7.4
[CmdletBinding()]
param(
    [string]$OutputDirectory,
    [string]$SigningDirectory = (Join-Path $env:LOCALAPPDATA 'PersonalAgentSigning'),
    [switch]$InitializeSigning,
    [switch]$SkipCompile,
    [switch]$SkipUi,
    [switch]$DebugWebView
)
$ErrorActionPreference = 'Stop'
$PSNativeCommandUseErrorActionPreference = $true
$repo = (Resolve-Path -LiteralPath (Join-Path $PSScriptRoot '..')).Path
Set-Location -LiteralPath $repo
if (!$env:JAVA_HOME -or !$env:ANDROID_HOME) { throw 'Set JAVA_HOME (JDK 21) and ANDROID_HOME.' }
$ndk = if ($env:ANDROID_NDK_HOME) { $env:ANDROID_NDK_HOME } else { Join-Path $env:ANDROID_HOME 'ndk\30.0.16248370' }
$llvm = Join-Path $ndk 'toolchains\llvm\prebuilt\windows-x86_64\bin'
$tools = Join-Path $env:ANDROID_HOME 'build-tools\35.0.0'
$sdk = Join-Path $env:ANDROID_HOME 'platforms\android-35\android.jar'
$env:PATH = "$env:JAVA_HOME\bin;$tools;$llvm;$env:PATH"
if (!$env:CARGO_TARGET_DIR) { $env:CARGO_TARGET_DIR = Join-Path $repo 'target' }
$target = [IO.Path]::GetFullPath($env:CARGO_TARGET_DIR)
if (!$OutputDirectory) { $OutputDirectory = Join-Path $repo 'out' }
$work = Join-Path $target ("apk-" + [guid]::NewGuid())
# aapt2 on Windows cannot reliably open an absolute resource path containing CJK characters.
$src = 'apps\android\src\main'
$classes = Join-Path $work 'classes'
New-Item -ItemType Directory -Path $OutputDirectory,$classes -Force | Out-Null
$version = (Get-Content apps\client\package.json -Raw | ConvertFrom-Json).version
$code = [int](Get-Content apps\android\version-code)
if ((Get-Content Cargo.toml -Raw) -notmatch ('(?m)^version = "'+[regex]::Escape($version)+'"')) {throw 'Version mismatch.'}
$name = if ($DebugWebView) { "personal-agent-$version-qa" } else {"personal-agent-$version-android"}
$apk = Join-Path $OutputDirectory "$name.apk"
if (!$SkipCompile -and !$SkipUi) {
    Push-Location apps\client
    try { npm run build } finally { Pop-Location }
}
foreach ($pair in @('aarch64-linux-android:arm64-v8a','x86_64-linux-android:x86_64')) {
    $triple,$abi = $pair.Split(':')
    $destination = Join-Path $work "lib\$abi"
    New-Item -ItemType Directory -Path $destination | Out-Null
    if (!$SkipCompile) {
        $variable = $triple.Replace('-','_')
        $tag = 'CARGO_TARGET_' + $variable.ToUpperInvariant()
        $flags = "--target=$($triple)26"
        [Environment]::SetEnvironmentVariable("$($tag)_LINKER", "$llvm\clang.exe")
        [Environment]::SetEnvironmentVariable("AR_$variable", "$llvm\llvm-ar.exe")
        [Environment]::SetEnvironmentVariable("CC_$variable", "$llvm\clang.exe")
        [Environment]::SetEnvironmentVariable("CXX_$variable", "$llvm\clang++.exe")
        [Environment]::SetEnvironmentVariable("CFLAGS_$variable", $flags)
        [Environment]::SetEnvironmentVariable("CXXFLAGS_$variable", $flags)
        & "$PSScriptRoot\release-rust.ps1" -Target $triple -Selection @('-p','agent-hub','-p','agent-mobile-runner','--lib') `
            -ExtraFlags @('-C',"link-arg=$flags",'-C','link-arg=-Wl,-z,max-page-size=16384')
    }
    foreach ($library in @('libagent_hub.so','libagent_mobile_runner.so')) {
        Copy-Item -LiteralPath "$target\$triple\release\$library" -Destination $destination
        $segments = & "$llvm\llvm-readelf.exe" -lW "$destination\$library" | Select-String '^\s*LOAD '
        if (!$segments -or ($segments | Where-Object { [Convert]::ToInt32(($_.Line -split '\s+')[-1],16) -lt 16384 })) {
            throw "Insufficient page alignment for $abi / $library"
        }
    }
}
$files = @((Get-ChildItem -LiteralPath "$src\java" -Recurse -File -Filter '*.java').FullName)
javac -encoding UTF-8 --release 11 -classpath $sdk -d $classes @files
$dexInput = @((Get-ChildItem -LiteralPath $classes -Recurse -File -Filter '*.class').FullName)
d8.bat --release --lib $sdk --min-api 26 --output $work @dexInput
aapt2.exe compile --dir "$src\res" -o "$work\compiled.zip"
$debugArgs = @()
if ($DebugWebView) { $debugArgs += '--debug-mode' }
aapt2.exe link -I $sdk -o "$work\unsigned.apk" --manifest "$src\AndroidManifest.xml" --version-name $version --version-code $code @debugArgs "$work\compiled.zip"
jar uf "$work\unsigned.apk" -C $work classes.dex -C $work lib
zipalign.exe -f -P 16 4 "$work\unsigned.apk" "$work\aligned.apk"

# Keep the persistent signing identity outside Git. Never put passwords on a command line.
$SigningDirectory = [IO.Path]::GetFullPath($SigningDirectory)
if ($SigningDirectory.StartsWith("$repo\", [StringComparison]::OrdinalIgnoreCase) -or $SigningDirectory -eq $repo) {
    throw 'Choose a private signing directory outside the repository.'
}
if ($DebugWebView) { $SigningDirectory = Join-Path $SigningDirectory 'qa' }
$store = Join-Path $SigningDirectory 'android.p12'
$wrap = Join-Path $SigningDirectory 'password.xml'
try {
    if ($InitializeSigning -and !(Test-Path -LiteralPath $store) -and !(Test-Path -LiteralPath $wrap)) {
        New-Item -ItemType Directory -Path $SigningDirectory -Force | Out-Null
        $acl = [System.Security.AccessControl.DirectorySecurity]::new()
        $owner = [System.Security.Principal.WindowsIdentity]::GetCurrent().User
        $acl.SetOwner($owner)
        $acl.SetAccessRuleProtection($true,$false)
        $acl.AddAccessRule([System.Security.AccessControl.FileSystemAccessRule]::new(
            $owner,'FullControl','ContainerInherit,ObjectInherit','None','Allow'))
        Set-Acl -LiteralPath $SigningDirectory -AclObject $acl
        $env:PA_SIGN_PASSWORD = [Convert]::ToHexString([Security.Cryptography.RandomNumberGenerator]::GetBytes(32))
        (ConvertTo-SecureString -String $env:PA_SIGN_PASSWORD -AsPlainText -Force) | Export-Clixml -LiteralPath $wrap
        keytool -genkeypair -storetype PKCS12 -keystore $store -alias personal-agent -storepass:env PA_SIGN_PASSWORD -keypass:env PA_SIGN_PASSWORD -dname 'CN=Personal Agent' -keyalg RSA -keysize 3072 -validity 20000 -noprompt
    }
    if (!(Test-Path -LiteralPath $store) -or !(Test-Path -LiteralPath $wrap)) { throw 'Signing identity missing. Restore it, or use -InitializeSigning for the very first build.' }
    $value = Import-Clixml -LiteralPath $wrap
    $env:PA_SIGN_PASSWORD = [System.Net.NetworkCredential]::new('local',$value).Password
    apksigner.bat sign --ks $store --ks-key-alias personal-agent --ks-pass env:PA_SIGN_PASSWORD --out $apk "$work\aligned.apk"
} finally {
    $env:PA_SIGN_PASSWORD = $null
}
apksigner.bat verify --verbose --print-certs $apk
zipalign.exe -c -P 16 4 $apk
Get-Item -LiteralPath $apk | Select-Object Name,Length
