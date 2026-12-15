# 验证与发布信任说明

这份文件把“怎么独立复核”写清楚。它不是“已经绝对安全”的保证；没有商业代码签名或独立审计的地方会明确标注。

## 公开 CI

- 工作流：`.github/workflows/ci.yml`；所有 job 权限仅 `contents: read`，不含发布密钥，也不发版。
- Windows Rust job：Rust 格式检查、Clippy 全目标 `-D warnings`、全工作区测试；先 npm ci/build 生成编译期内嵌 UI。
- Windows Web job：npm ci、typecheck、构建、编译调试宿主、默认 Playwright 套件。
- Ubuntu Linux job：npm ci、typecheck、构建、Rust 全工作区测试、安装 Playwright Chromium、构建 Linux 宿主、运行默认 Playwright。
- Windows `release-windows` job：重新 npm ci/build 后 `cargo build --locked --release -p agent-hub --bin personal-agent`，再用 `tools/verify-binary.py` 对这个 release EXE 做真实 headless 启动，检查版本、未认证拒绝、API、项目/资料上传、草稿、搜索和 schema 路径；输出SHA256并用 `actions/upload-artifact@v4` 上传该便携EXE。这是**未签名调试/验证用release二进制产物**，不是正式签名的 NSIS 安装器，也没有替代发布前的安装、升级、签名清单验证。run 49457042288（提交b779fa6）的 release-windows job 日志有 `windows x86_64 0.16.13 -> 0.16.13 PASS`，artifact id 16841921058、ZIP SHA256 `19f7ec59…`；该run的web首次另有peers用例失败，重跑后整体成功。**最终0.16.14提交b96523c的 run 49460331226 是 attempt 1，rust/web/linux/release-windows 四个job首次全部success**，release-windows构建/verify-binary/上传步骤成功，公开artifact元数据可见（未签名、90天）。独立匿名下载artifact返回401，需要的GitHub认证与下载方式不应当被误解为无需登录；它是未签名构建产物，不是发布的13个签名资产。
- 2026-12-15 的历史绿记录：**0.16.3 最终源码提交 `82acc64` 的 run [49394503982](https://github.com/Ann5t/personal-agent/actions/runs/49394503982) 的 rust/web/linux 三个 job 全部成功**，Linux job 的安装 Chromium、构建宿主和默认 Playwright 均成功。此前 `4009e0d` 的 run 49390865465 与0.16.2 `238889c` 的 run 49387805664 也三平台成功；这些是前一提交的证据，不拿来代替最终提交。结果以 Actions 当前页面为准。
- `release-verify`（Ubuntu）与`release-install-verify`（Windows）只在正式 Release `published` 或手动`workflow_dispatch`（可给`release_tag`，空则取latest）时运行：用公开`GH_TOKEN`只读下载正式资产，`node tools/verify-release.mjs <资产目录> <版本>` 仅用仓库`tools/release-key.txt`公钥验证Ed25519签名+11条SHA-256（**不读取私钥、不构建新签名包**）；Windows job再加官方安装器`python tools/windows/verify.py`静默安装/升级/卸载验证。2026-12-15对正式v0.16.15的`workflow_dispatch` run 49477351419：`release-verify`与`release-install-verify`均success；正式v0.16.16发布触发run 49490952394：release-verify/release-install-verify/rust/web/linux/release-windows全部success。
- 默认 CI 不含完整安装版隔离运行、本机转写等需要额外环境/媒体模型的用例，这些在默认套件中按环境跳过。维护者本地在对应安装版上的164项全量验收（0.16.0–0.16.16）不是每一步都由默认CI复现；真实DeepSeek官方API/一次Brave搜索已由维护者用用户自备密钥做最小验收（未进CI，不发密钥），但完整聊天/GUI自动联网编排、ChatGPT、阿里云实网、真机仍未全部验证。

## 发布资产怎么核对

- 正式 Release 的 `SHA256SUMS.txt` 覆盖所有平台包、Android APK、LICENSE 和 THIRD-PARTY；`SHA256SUMS.sig` 是发布者 Ed25519 签名（message前缀 `personal-agent-sums-v1`）。
- 内置校验使用 `tools/release-key.txt` 的公钥。该文件与本仓库同处一个信任域：如果 GitHub 账号/仓库被完全攻陷，攻击者可同时改资产和仓库中的公钥。**这不是独立信任根**；高保证场景应联系维护者，通过独立渠道比对公钥指纹，或采用 Windows商业代码签名/外部可验证的签名日志。
- 发布公钥文件SHA-256（方便人工比对；同样需要从独立渠道确认才有防替换意义）：`0db75ef661a1a2aa774a7582b7a25c27919dfad9fe6ebfe3d3784968f7e3b58c`。
- GitHub Release 是发布者账号控制下的分发渠道；GitHub 自动生成的源码归档带许可证，预编译资产由上述私钥签名的清单校验。

## 本地可复核命令（需自备构建环境）

- `cargo fmt --all -- --check`
- `cargo clippy --locked --workspace --all-targets -- -D warnings`（先构建客户端 dist）
- `cargo test --locked --workspace`
- `cd apps/client; npm ci; npm run typecheck; npm run build; npm test`
- `node tools/verify-release.mjs <资产目录> <版本>`（只用公钥验证正式签名和哈希；无需私钥）
- `python -B tools/windows/verify.py <解压到ASCII路径的发布目录>`（NSIS静默安装/升级/卸载保留）
- `cargo test -p agent-hub --lib releases::tests::packaged_manifest -- --ignored`（设 `PA_TEST_RELEASE` 指向已签发布目录，用内置公钥验签整张清单）

## 已知未闭环

- Windows安装器无商业Authenticode签名；Android使用正式Android签名证书但未上架商店。
- 2026-12-15内部安全复核修复：普通已连接设备的“管理设备”权限此前默认开放，与README默认关闭承诺冲突；现默认`devices:false,backup:false`，并在升级时对旧配置一次性关闭`devices`（保留用户已开启的`backup`，主设备可再开启）。已有配置迁移保留手动再启用的设置，测试见`devices::tests`与peers/registration。
- Playwright稳定性的一个已复现根因：`organize.spec`在第二次删除项目后未等待删除/刷新完成就立即打开归档，随后`useWorkspace`的 unavailable effect调用`close()`清掉刚打开的dialog，导致60s等不到“最近删除”。测试已在删除后用用户可见状态（nav不再含项目）同步；修复前repeat16 2败，修复后48/48通过。详见工作台交接10；这不代表所有旧flake都已解释。
- 没有独立第三方安全审计；真实账号、外部模型/搜索、阿里云实网、Android/Windows ARM64真机以及Android/iOS/鸿蒙多机型未验收。
- 跨版本协议兼容、设备细粒度权限、Slint完整客户端迁移仍为后续工作；Slint目前只在 `prototypes/slint-native`（不随产品构建）。
