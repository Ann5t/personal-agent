# Slint 预览版

[安装与首次连接](../../docs/独立服务端与直连.md) · [本版变化](../../docs/releases/0.22.0-preview.1.md) · [已发布版本](https://github.com/Ann5t/personal-agent/releases)

## 验证下载

用 Node.js 22 在可信的同版源码目录运行。已有完整安装包时，把 14 个文件单独放在 `download` 目录，直接执行第二行。源码压缩包留在目录外。版本发布后可用第一行通过 GitHub CLI 下载。

```sh
gh release download v0.22.0-preview.1 --repo Ann5t/personal-agent --dir download
node tools/preview/verify.mjs download 0.22.0-preview.1
```

脚本用[仓库公钥](../release-key.txt)检查清单签名、各文件的 SHA-256 和 Linux 安装包签名。文件缺失、多出或被改动时都会失败。Windows 安装程序和 ZIP 使用清单验签，未使用 Authenticode 代码签名。Android 还使用 APK 签名。

全套核验需要两个 APK、两个 Windows 包、Linux 安装包和独立服务端、浏览器扩展、依赖源码、三份许可文件、清单、签名与 `SHA256SUMS.txt`。只想安装时，在[首页](../../README.md)选对应设备即可。

## 从源码构建

涉及协作文稿、附件或跨端状态的改动，请同时运行[七组回归与形式验证](../../docs/关键规则验证.md)。`--tools-only` 需要 Linux 的同版服务端。CI 会逐项核对关键测试实际运行并通过。

在仓库根目录使用 Rust stable、Python 3.11+。Windows x64 需要 MSVC 和 Windows SDK。Linux x64 需要 C/C++ 工具链、字体和桌面运行库。Linux 的隔离计算测试还需要可用的 bubblewrap 和用户命名空间。依赖见 [CI](../../.github/workflows/ci.yml)。

```sh
cargo fetch --locked
cargo fetch --locked --manifest-path apps/slint/Cargo.toml
python -B tools/preview/check.py --font NotoSansSC.ttf
# Linux 发行包需要指定绝对路径。Windows 跳过下一行。
export READING_FONT="$PWD/NotoSansSC.ttf"
cargo build --release --locked --manifest-path apps/slint/Cargo.toml --bin personal-agent-slint
```

缺少字体时，检查脚本会下载固定版本的 Noto Sans SC 并校验散列。也可从文件名以 `client-dependencies.zip` 结尾的发布附件解出字体。打包时会检查 Linux 客户端和 Android 每种架构的本地库里各只含一份该字体。Linux 自行编译未指定字体时使用系统字体，需要系统提供中文字体。桌面程序位于 `apps/slint/target/release`。Windows 和 Linux 都要另行构建主服务。原生桌面端在同目录的 `host` 子目录里找到版本一致的服务端后，才会显示本机工作区入口。需要和安装包一致的布局时，使用下方打包步骤。

```sh
cargo build --release --locked -p agent-chat-service --bin agent-chat-service
```

公开的 Linux x64 包以服务端 glibc 2.34、客户端 glibc 2.35 为最低版本。请在符合要求的构建环境中链接。新系统上仅运行本机测试，可能漏掉目标系统缺少的符号。安装验证会用 binutils 的 `readelf` 检查两个程序，再试装。

### Android

在 Windows 上准备 PowerShell 7.4+、JDK 21、Android SDK 35、Build Tools 35.0.0 和 NDK 30.0.16248370。设置 `JAVA_HOME`、`ANDROID_HOME`。在前面两条 `cargo fetch` 完成后生成许可清单，再构建 ARM64 单架构包和同时支持 ARM64、x86_64 的通用包。两包共用相同的资源和 ARM64 程序。

```powershell
rustup target add aarch64-linux-android x86_64-linux-android
python -B tools/preview/dependencies.py --notices THIRD-PARTY.txt --sources dependencies.zip --font NotoSansSC.ttf
pwsh -File tools/preview/android.ps1 -Font NotoSansSC.ttf -Notices THIRD-PARTY.txt -OutputDirectory build-apk -Unsigned
```

用 Android SDK 的 `apksigner` 和自己的密钥签名后才能安装。签名不同的包不能覆盖官方预览版。请在独立测试设备或模拟器上试用。

### 公开打包前

先为本机用户目录设置通用的编译路径，再构建要分发的程序。即使关闭调试信息，原生依赖的报错位置仍可能带有本机用户名。打包脚本会拒绝带有常见用户目录前缀的桌面程序、服务端和 APK 内的原生库。Windows 上可在新的 PowerShell 会话中先执行以下命令，再运行上方的 Windows 和 Android 构建步骤。

```powershell
$env:CARGO_ENCODED_RUSTFLAGS = "--remap-path-prefix=$env:USERPROFILE=/builder"
```

Linux 可在构建前使用 `export CARGO_ENCODED_RUSTFLAGS="--remap-path-prefix=$HOME=/builder"`。已有自定义编译参数时，将路径替换参数加入现有设置，完成后检查产物。

网页摘录扩展直接使用 [apps/browser-clip](../../apps/browser-clip) 里的文件，无需编译。检查脚本核对版本和所需权限，安装验证脚本对照源码逐一检查 ZIP 内容。

### 生成安装包

使用签过名的两个 APK、两组桌面和主服务程序，以及上一步生成的声明和依赖压缩包。Windows 安装器使用 [NSIS 3](https://nsis.sourceforge.io/)。跨平台构建时可指定 `MAKENSIS` 和 `NSISDIR`。以下示例在 Linux 运行，`win`、`linux` 目录下分别放对应平台的发行程序，`staged` 须尚不存在。

```sh
v=$(cat tools/preview-version)
python3 -B tools/preview/package.py \
  --windows win/personal-agent-slint.exe --windows-server win/agent-chat-service.exe \
  --linux linux --apk "build-apk/personal-agent-$v-android.apk" \
  --apk-arm64 "build-apk/personal-agent-$v-android-arm64.apk" \
  --notices THIRD-PARTY.txt --dependencies dependencies.zip --out staged
```

Linux 桌面安装包只存一份中文字体。安装时从桌面程序恢复主服务所需的同一份字体并核对摘要。安装验证也会检查只装客户端时没有创建主服务。Windows 安装验证会在隔离目录测试安装、占用时拒绝修复、同版修复和卸载，确认没有改动用户另存的文件。

## 源码与许可

[原项目代码和服务端](../../LICENSE)使用 MIT 许可。包含 Slint 的预览客户端按 [GPLv3](../../COPYING) 分发。应用源码、两个 Cargo 锁文件与构建脚本均在本仓库中。同版附件 `personal-agent-0.22.0-preview.1-client-dependencies.zip` 包含客户端锁定的原始 Rust 依赖源码包和字体。第三方许可见附件 `THIRD-PARTY.txt`。

打包脚本 [package.py](package.py) 列出各平台所需文件。打包前会运行 `cargo fmt --all -- --check`，构建机需安装 rustfmt。[sign.mjs](sign.mjs) 仅供持有发布密钥的维护者使用。安装验证脚本 [verify_packages.py](verify_packages.py) 会先验签，再在临时目录测试桌面安装和卸载、主服务换版隔离、同版备份与恢复。
