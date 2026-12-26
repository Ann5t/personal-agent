#Requires -Version 7.4
# Local debug APK only. Does not install or use product signing keys.
param(
    [switch]$Chat,
    [switch]$SurfaceLab,
    [ValidateSet("x86_64","arm64-v8a")]$Abi="arm64-v8a",
    [string]$DebugKeyStore
)
$ErrorActionPreference='Stop'
$PSNativeCommandUseErrorActionPreference=$true
# A build cache can change between ABIs or checkouts. An explicitly selected
# lab signer must already exist. Never silently replace it with a new key.
if ($DebugKeyStore) {
    $DebugKeyStore=(Resolve-Path -LiteralPath $DebugKeyStore).Path
}
$lab=Split-Path $PSScriptRoot
$project=if($Chat){Join-Path $lab '../../apps/slint'}else{$lab}
$name=if($Chat){"PersonalAgent-$Abi.apk"}else{"OpticsLab.apk"}
$arch=if($Abi -eq "x86_64"){"x86_64"}else{"aarch64"}
$ndk=$env:ANDROID_NDK_HOME
$llvm="$ndk/toolchains/llvm/prebuilt/windows-x86_64/bin"
$env:Path="$env:JAVA_HOME/bin;$llvm;$env:ANDROID_HOME/build-tools/35.0.0;$env:Path"
$env:CC_aarch64_linux_android="$llvm/clang.exe"
$env:CFLAGS_aarch64_linux_android='--target=aarch64-linux-android26'
$env:AR_aarch64_linux_android="$llvm/llvm-ar.exe"
$env:CARGO_TARGET_AARCH64_LINUX_ANDROID_LINKER="$llvm/clang.exe"
if(!$env:CARGO_TARGET_DIR){$env:CARGO_TARGET_DIR="$env:LOCALAPPDATA/ReadingLabArm64"}
$env:READING_FONT="$env:WINDIR/Fonts/NotoSansSC-VF.ttf"
$sdk="$env:ANDROID_HOME/platforms/android-35/android.jar"
$env:CC_x86_64_linux_android="$llvm/clang.exe"
$env:CFLAGS_x86_64_linux_android="--target=x86_64-linux-android26"
$env:AR_x86_64_linux_android="$llvm/llvm-ar.exe"
$env:CARGO_TARGET_X86_64_LINUX_ANDROID_LINKER="$llvm/clang.exe"
Push-Location $project
try {
    $extra=@()
    if($SurfaceLab){
        if(!$Chat){throw 'Use -Chat with -SurfaceLab'}
        $extra=@('--features','surface-lab')
        $name="SurfaceLab-$Abi.apk"
    }
    cargo rustc @extra --locked --release --lib --target "$arch-linux-android" -- -C "link-arg=--target=$arch-linux-android26" -C link-arg=-Wl,-z,max-page-size=16384
    $work=New-Item -ItemType Directory -Path "$env:CARGO_TARGET_DIR/apk-$([guid]::NewGuid())"
    Copy-Item android/AndroidManifest.xml,"$PSScriptRoot/Reader.java" $work
    if($Chat){
        # Debug keys never occupy the published application's install identity.
        $manifest=Join-Path $work 'AndroidManifest.xml'
        $package=if($SurfaceLab){'lab.pa.surface'}else{'lab.pa.chat'}
        $label=if($SurfaceLab){'PA 排版对照'}else{'Personal Agent 实验'}
        $xml=[xml](Get-Content $manifest -Raw -Encoding utf8)
        $xml.manifest.SetAttribute('package',$package)
        $xml.manifest.application.SetAttribute('label','http://schemas.android.com/apk/res/android',$label) | Out-Null
        $xml.Save($manifest)
    }
    $sources=@('Reader.java')
    if($Chat){
        Copy-Item android/ChatActivity.java,android/Alerts.java,android/Export.java $work
        Copy-Item -LiteralPath android/res -Destination $work.FullName -Recurse
        $sources+=@('ChatActivity.java','Alerts.java','Export.java')
    }
    Set-Location $work
    New-Item -ItemType Directory -Path classes,lib/$Abi|Out-Null
    Copy-Item "$env:CARGO_TARGET_DIR/$arch-linux-android/release/libreading.so" lib/$Abi/
    llvm-strip.exe --strip-unneeded lib/$Abi/libreading.so
    if($Chat){
        # Keep the Java package stable for the chat and layout test manifests.
        aapt2.exe compile --dir res -o compiled.zip
        aapt2.exe link -I $sdk -o unsigned.apk --manifest AndroidManifest.xml --custom-package lab.pa --java generated compiled.zip
        $sources+='generated/lab/pa/R.java'
    }else{
        aapt2.exe link -I $sdk -o unsigned.apk --manifest AndroidManifest.xml
    }
    javac -encoding UTF-8 --release 11 -classpath $sdk -d classes @sources
    jar cf classes.jar -C classes .
    d8.bat --release --lib $sdk --min-api 26 --output . classes.jar
    New-Item -ItemType Directory -Force assets | Out-Null
    Copy-Item "$PSScriptRoot/OFL.txt" assets/OFL.txt
    jar uf unsigned.apk classes.dex lib/$Abi/libreading.so assets/OFL.txt
    zipalign.exe -f -P 16 4 unsigned.apk aligned.apk
    $key=if($DebugKeyStore){$DebugKeyStore}else{"$env:CARGO_TARGET_DIR/optics-debug.p12"}
    if(!(Test-Path $key)){
        keytool -genkeypair -alias lab -keyalg RSA -keysize 2048 -validity 365 -keystore $key -storepass android -dname 'CN=Reading Lab Debug'
    }
    apksigner.bat sign --ks $key --ks-pass pass:android --out OpticsLab.apk aligned.apk
    apksigner.bat verify --verbose OpticsLab.apk
    zipalign.exe -c -P 16 4 OpticsLab.apk
    Copy-Item OpticsLab.apk "$env:CARGO_TARGET_DIR/$name"
} finally { Pop-Location }
