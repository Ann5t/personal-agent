# 从零重建的 Slint 原生客户端：架构提案（研究稿）

> 日期：2026-12-15。分支：`slint-rewrite`。任务：`task-8`（研究提案，只写本文件；未改生产代码、未 commit、未读取任何真实密钥，未运行实现或构建）。

> 本文是可供逐项访谈和拆分任务使用的**架构建议**，不是已批准的产品需求，也不是功能对等声明。旧 React 客户端里的既有行为只是「旧版参考」；每项功能仍须先确认是否做、边界和验收，再进入实现。

## 0. 结论摘要

1. **推荐「同进程 Trusted Gateway + 独立 UI 状态层 + Slint 视图」**（方案 B）。`apps/hub` 继续是唯一拥有 SQLite、密钥、设备连接、任务和文件的服务；新增的 `client-core` 只做与 UI 无关的状态、命令编排和长轮询；`client-slint` 只负责 Slint 组件、模型和 UI 线程适配；`apps/hub` 内增加一个复用现有命令分派路径的 in-process Gateway。常规请求不走本机 HTTP、不把会话令牌交给界面。
2. **本机 loopback HTTP 服务不删除**：它仍然是 OAuth 回调、下载/导出/播放、旧 React 回退界面，以及后续可能保留的外部入口所依赖的服务。方案 B 不是把服务拆掉，也不是让 Slint 直连远端设备的 TLS 协议。
3. **事件流不另起一套协议**：继续用「快照 + revision 游标 + `/api/changes?after=` 长轮询」。本机请求变得进程内之后，轮询和刷新调度进入 `client-core`；不要误把 revision 通知当增量数据，也不要先造一套 token 级流式 WebSocket。只有在实测证明轮询不够时，才在同一个 `ChangeFeed` 抽象后面加推送。
4. **建议的第一个可运行垂直切片**（只建议，待功能确认）：Windows x64 开发入口 → 在既有本机工作区里列出既有对话 → 打开一条既有对话，以纯文本显示最新一页 → 用系统中文输入法写一条纯文本 → 通过既有 `send` 命令发出 → 看到回复经 revision 刷新到完成 → 重启后仍在。配对、首启引导、附件、Markdown、设置、搜索、Android 等全部不在切片内。详见第 10 节。
5. **必须先做可行性门禁，不应等最后才发现**：跨平台中文输入法（真实 IME，不是自测注入）、Windows/Linux 读屏、Linux 桌面包（当前以 musl 静态单文件发布）、Android 的 NativeActivity 宿主与打包。尤其是 Android 无障碍：1.19.1 的 Slint Android 后端 crate 中未看到 accessibility/AccessKit 集成，必须在早期用真机或模拟器验证 TalkBack；未验证前不得称 Android 可无障碍对等。
6. 阶段 0 原型的只读 300 项列表只能证明 `VecModel`/`ListView` 的窄路径可行；它**没有**证明活 Hub 认证、写入、流式、Markdown、图片/PDF、IME、读屏、高 DPI、Android 或 Linux。本方案不把原型当作 go/no-go 结论。

### 需求覆盖索引

| 任务要求 | 本文位置 |
| --- | --- |
| 现状事实（Hub API、认证、事件流、客户端、宿主、原型） | 第 2 节 |
| 至少两个方案、推荐、loopback vs in-process | 第 3 节 |
| crate/进程边界、复用 Hub/数据库/认证 | 第 4 节 |
| 统一 API 与事件流、状态管理 | 第 4.3、4.4 节 |
| 线程/事件循环/异步 | 第 5 节 |
| 中文输入、字体、可访问性验证 | 第 6 节 |
| 平台宿主、Android 打包 | 第 7 节 |
| 逐项迁移测试与 CI 策略 | 第 8 节 |
| 风险清单 | 第 9 节 |
| 第一个可运行垂直切片（只建议） | 第 10 节 |
| 可并行分包 | 第 11 节 |
| 可回退阶段与门槛 | 第 12 节 |
| 待确认事项 | 第 13 节 |

## 1. 边界、依据与术语

### 1.1 本文边界

- 只读调研：`apps/hub`、`crates/*`、`apps/client`、`apps/android`、`apps/hub/src/desktop*`、`prototypes/slint-native`、`.github/workflows/ci.yml`、`tools/build-android.ps1`、`tools/build-linux.sh`、`docs/*`。没有读取真实密钥、个人数据目录或签名材料。
- 不改生产代码、不实现、不 commit。本文件是唯一写入物。
- 最终目标是 Windows、Linux、Android 的 Slint 原生客户端；0.16.16 的 React/WebView 客户端只作回退与对照，不是要长期并行维护的第二套产品。新功能的需求仍要逐项访谈确认。
- 平台口径沿用现有文档：Windows x86_64（本轮只实测过 x86_64；ARM64 交叉构建过但未真机）、Linux x86_64/ARM64（ARM64 目前只有 QEMU 用户态证据）、Android 8.0+（minSdk 26）的 arm64-v8a 与 x86_64。
- 「功能对等」只在对应平台、对应功能通过逐项验收后成立； Windows 通过不自动代表 Linux/Android 通过。

### 1.2 本文依据的现有文档

- [slint-migration.md](../slint-migration.md)：阶段 0 原型事实、GPLv3 已由用户于 2026-12-15 选择、后续门槛（第 46–50 行）。
- [交付规则](../交付规则.md)：先原型、逐项验收、先正向/取消/异常、真实界面复验、版本与安装身份稳定（第 7–33、40–45 行）。
- [产品与交互](../产品与交互.md)、[开发与验证](../开发与验证.md)：320–430 像素窄屏、约 44 像素热区、键盘/返回/读屏名称；结构、测试和发布方式。
- 外部官方资料：Slint Android 指南 <https://docs.slint.dev/latest/docs/slint/guide/platforms/mobile/android.md>；Slint testing backend <https://docs.rs/i-slint-backend-testing/latest/i_slint_backend_testing/>；`i-slint-backend-winit` 1.19.1 的 accessibility 说明 <https://crates.io/crates/i-slint-backend-winit/1.19.1>；`i-slint-backend-android-activity` 1.19.0 的 Android IME 说明 <https://crates.io/crates/i-slint-backend-android-activity/1.19.0>。

### 1.3 术语

- **Hub**：当前 `apps/hub` 这个库/进程。它同时拥有本地数据库、本机 HTTP 服务、设备连接表、远端工作区通道、执行/收件箱/提醒等后台任务。
- **本地工作区 / 已连接工作区**：Hub 当前选中的数据集。可能是本机数据库，也可能是通过设备 TLS 连接到的另一台主服务。二者对客户端暴露同一套命令。
- **快照**：`overview`、`thread` 等命令返回的当前状态 JSON，不是事件增量。
- **revision**：Hub 的单调变更游标。`/api/changes?after=` 只返回 `revision`，不返回变化内容。
- **旧 React**：0.16.16 的 `apps/client` React/TypeScript 界面。只作回退、对照和已有自动化基线；不是新功能的默认来源。
- **Gateway**：本文建议的 in-process 端口。UI 状态层通过它调用 Hub 的现有命令分派，不直接拿到 `Store`、`Links` 或密钥。

## 2. 现状基线（已核对的事实）

### 2.1 Hub 是唯一的数据与业务所有者

- `apps/hub/src/lib.rs:37-46` 的 `App` 持有 `Store`、`Transport`、`Links`、`clock`、聊天授权计划和传输状态；`App::open` 用 `active.lock`（`try_lock`）保证一个数据目录同一时刻只有一个 Hub 进程/实例（`lib.rs:53-87`）。因此两个 UI 同时打开同一数据目录不是可以忽略的小事。
- `App::start` 绑定 `127.0.0.1` 的临时端口，生成随机会话令牌，URL 形如 `http://127.0.0.1:{port}/#{token}`；随后启动 host、workers、inbox 和 axum 服务（`lib.rs:102-116`）。`runtime()` 建的是 3 线程的 Tokio multi-thread runtime（`lib.rs:119-126`）。
- `apps/hub/src/devices/proxy.rs:112-213` 的 `client_action` 是所有客户端命令的核心入口：当前工作区是本地时，大多数命令走 `App::execute`；当前工作区连接到远端时，改走设备连接；`stage(local)`、`draft/save_draft/location`、`interrupts`、`check_update/install_update`、`members` 有本机特例。`route` 用 `x-workspace` 与当前 workspace id 比较，不匹配直接返回「当前设备已切换」（`proxy.rs:97-108`）。
- `server.rs:144-156` 在进入 `client_action` 之前还分派了 `chatgpt_login/status/cancel` 到 `browser_action`，并禁止部分 `chatgpt` 写入。**in-process Gateway 必须复用这一层顶层分派，不能只包 `client_action` 或直接调用 `App::execute`**，否则远端路由、本机草稿、登录限制和安全边界会悄悄分叉。
- 工作区切换、连接、配对、设备目录、后台任务都由 Hub 拥有；UI 不直接读写 SQLite。数据库结构、备份、凭据加密都在服务侧；客户端只调用命令。

### 2.2 本机 loopback 的认证与 HTTP 面

`apps/hub/src/server.rs:38-63` 的路由包括：`POST /api`（通用 JSON 命令）、`POST /api/devices`（设备管理命令）、`GET /api/changes?after=`（共享的 revision 长轮询）、`/auth/callback|received|declined|incomplete`（ChatGPT 浏览器授权回调）、下载/导出/播放/备份/更新等端点。`server.rs:66-96` 的中间件对**所有**请求检查 `Host` 必须精确等于 `127.0.0.1:{port}`；`Origin` 若存在必须等于此源；路径以 `/api` 开头时还必须带 `Authorization: Bearer <token>`，用常量时间比较。响应统一加 `Cache-Control: no-store`、`X-Content-Type-Options`、`Referrer-Policy`、`CSP`。

- 令牌每次 `App::start` 重新随机生成（两个 `new_id`），只在 URL 的 `#` 片段里传出；旧 React 在 `api.ts:35-40` 把它存入 `sessionStorage` 并立刻从地址栏移除。Windows 宿主把该 URL 交给 Wry WebView（`desktop/windows.rs:70-88`），Android 由 JNI 返回给 Java 的 `showClient`（`android.rs:14-27`、`MainActivity.java:166-170`）。
- 原生客户端若走 loopback，必须另行设计令牌交接（例如继承的管道/只在本机可访问的 IPC），不能把含令牌的 URL 放进命令行、日志或崩溃信息；本方案不推荐把它作为最终形态。
- loopback 地址硬编码 `127.0.0.1`，不监听 IPv6 或网卡；服务端 `protect` 的 Host/Origin/令牌语义仍是旧 React 的安全边界，本文所有改动都不得削弱它。
- 本机 API 是「全部能力」入口：能改设置、读文件、操作设备、导出备份等。即使 in-process，也必须保持「界面只能调用明确迁移的命令」的最小权限原则。

### 2.3 事件流：revision 长轮询，不是 SSE/WebSocket，也不是增量流

- `server.rs:118-124` → `proxy.rs:215-227`：`changes(after)` 订阅本地 `clock`；若当前是远端工作区，则把 `/v1/changes` 发给远端连接；本地无变化时最多等 20 秒再返回 `{revision}`。`App::changed` 在写操作后把 `db.revision()` 发进 `watch`（`lib.rs:89-99`）。
- 旧 React 的 `workspace.ts:324-367` 每轮先 `Promise.all([overview, thread(watch)])` 取快照，并以 `min(view.revision, active.revision)` 作为游标；`workspace.ts:369-418` 的 `sync` 循环再调用 `changed(marker)`。revision 变了就刷新，约 45 ms 后再轮询；断线按 1600 ms 退避；`AccessLost`/`PairingRevoked`/`ExpiredError` 各有终止或回本地路径。
- `apps/client/src/api.ts:122-134` 的 `changed` 只解出 `revision`。所以新客户端也应当把「收到 revision 变化」理解为「快照失效，需要重新读取」，不要自己推断消息增量或假定每个 revision 对应一条消息。
- 旧 React 的草稿保存是串行队列、约 190 ms 防抖、页面隐藏/离开时补写（`workspace.ts:77-290`）；大文件按 1 MiB 分块、断点续传并核对摘要（`api.ts:141-420`）。这些是未来逐项迁移时的行为参考，不应在第一个切片里顺带实现。
- 旧 React 的输入法、焦点、可访问性、`useLive` 预览轮询、滚动/手势、通知等都有自己的浏览器状态；它们不是 Hub 的公共协议。

### 2.4 现有平台宿主

| 平台 | 当前事实 | 对 Slint 的含义 |
| --- | --- | --- |
| Windows | `personal-agent` 同一进程先启动 Hub，再用 Tao 事件循环 + Wry 创建 WebView2 窗口（`desktop.rs:113-120`、`desktop/windows.rs:59-112`）；`--check-ui` 靠 WebView 的 IPC `ready` 退出；关闭窗口即退出。 | 新窗口只能占一个主线程事件循环；winit 和 Tao/Wry 不能同时在同一线程跑。需要明确的 UI 选择/切换和单实例语义；WebView2 只保留给回退。 |
| Linux | 同一二进制：有图形会话时启动 Hub 并通过 `xdg-open` 打开默认浏览器；`xdg-open` 在子线程等待（`desktop/linux.rs:54-64`）；再次打开/退出靠数据目录派生的抽象 Unix 套接字（`linux.rs:26-52,66-95`）。无 `DISPLAY`/`WAYLAND_DISPLAY` 时进入 `--headless`。 | 原生窗口需要 winit 的 X11/Wayland 支持；当前「无界面服务 + 浏览器」模式仍要保留（是否长期保留 Web UI 是产品问题）。Linux 发布当前是 musl 静态单文件，和图形系统库的兼容性需要专门验证。 |
| Android | Java `MainActivity` 建 WebView，`startFor` 调 `System.loadLibrary("agent_hub")` 和 JNI `startLocal(directory, secret)`；Hub 以 JNI 库形式同进程启动本地 HTTP 服务（`MainActivity.java:79-91`、`hub/src/android.rs:14-44`）。`LocalKey` 用 Android Keystore 包装设备密钥；手机没有本地工作区，只有设置/连接类命令（`proxy.rs:11-39`）。大量系统能力经 JS 桥 `PersonalAgent`：文件选择、拍照、分享、语音/TTS、通知 JobService、更新安装、导出保存等（`MainActivity.java:372-463`、`AndroidManifest.xml`）。 | Slint 官方 Android 后端要求 Activity 是 `android.app.NativeActivity` 或其子类，入口是 Rust cdylib 的 `android_main`。现有 Java 能力不能靠 `window.PersonalAgent` 再调用，必须逐个重新接线。不能假设把 WebView 换成一个控件即可。 |

Android 现状补充：`apps/android` 只是隔离计算的 Rust cdylib（`agent_mobile_runner`，`CalculationService` 在 isolatedProcess 中加载），不是 UI。`apps/hub` 才是手机上的 UI 服务库。通知扫描 `InboxJob` 会在后台进程冷启动同一 Hub（`MainActivity.startFor` 的注释说明 Activity 与 JobService 共用进程和 Keystore）；这要求新的原生入口不能破坏 `startFor` 的共享启动路径和单实例锁。

### 2.5 Slint 原型实际证明了什么、没有证明什么

- `prototypes/slint-native` 是**独立 Cargo 工程**（`Cargo.toml` 末尾 `[workspace]` 故意不属于根 workspace）。锁文件是 Slint 1.19.1（`Cargo.lock:3964-3965`），含 winit/FemtoVG/software 等依赖。
- 原型只读取 `sample-overview.json`（来自真实本地 Hub 0.16.15 的 300 项只读快照）；`main.rs:35-70` 用 `VecModel`/`ListView` 做关键字过滤、选择和详情显示，`PA_SLINT_SELF_TEST=1` 直接调用 Slint 回调验证。
- README 明确说没有账号、发送、附件、登录、数据库写入、流式回答、Markdown、图片/PDF、设备权限、Windows ARM64、Linux、Android；IME 仅编译绑定，真实键盘输入/IME 未直接验证（`docs/slint-migration.md:30-34`）。界面还在 `ui/app.slint:7` 硬编码了 `Microsoft YaHei UI`。
- 结论：原型足以支撑「继续做架构和可行性试验」，不足以给性能/可用性/可访问性/Android go/no-go。本文不重复它的启动数字作为承诺。

### 2.6 现有测试、CI 与发布约束

- 根 workspace 成员是 `apps/hub`、`apps/android`、`crates/domain|protocol|storage|providers|runner`，Rust 2024、rust-version 1.100（`Cargo.toml:1-8`）。原型不在其中。
- `.github/workflows/ci.yml` 现有 Windows `rust`（fmt、clippy all-targets、全 workspace tests）、Windows/Linux `web`（类型检查、Vite build、Playwright）、Linux tests、release-windows 和发布后验证；**没有 Android 构建/测试 job**。CI 的 Playwright 是 DOM 自动化，不能直接拿来测 Slint。
- 现有测试数据策略是临时目录/合成数据/本地模拟服务（`docs/开发与验证.md` 的验收段）；新原生测试必须沿用这种隔离，不依赖真实账号或密钥。
- Android 构建是手工脚本：`tools/build-android.ps1:38-62` 用 cargo 编 `libagent_hub.so` 和 `libagent_mobile_runner.so`，`:63-72` 自己 `javac`/`d8`/`aapt2`/`zipalign`，`:74-105` 用仓库外签名目录和 `apksigner`；没有 Gradle。运行需要 JDK 21、SDK 35、Build Tools 35.0.0、NDK 30.0.16248370，ABI 是 arm64-v8a/x86_64，minSdk 26/targetSdk 35。
- Linux 发布是 musl 目标并用 Zig 交叉编译（`tools/build-linux.sh:20-40`），与当前发行「单文件」定位一致；ARM64 的 GUI 验证不能只算 QEMU 用户态结果。
- Slint 许可：用户已选 GPLv3；一旦对外分发含 Slint 的二进制，组合分发须履行 GPLv3，README/LICENSE/第三方声明要说明组合关系（`docs/slint-migration.md:12-18`）。新依赖也要进入现有 notices/许可流程。

## 3. 方案比较与推荐

### 3.1 方案 A：独立 Slint 进程，经 loopback `/api` 接入现有 Hub

**做法**：保留 Hub 为独立服务进程（或沿用当前 `personal-agent --headless --ready-file`），新 Slint 可执行文件拿到本机 session URL 后，用 `reqwest`/HTTP 调用与旧 React 完全相同的 `/api`、`/api/changes` 和下载端点。UI 进程崩溃不影响 Hub（在 Hub 独立运行时）。

优点：
- 几乎不改 Hub 的命令分派和认证；HTTP 合同已经在用，起步快；可在 Windows/Linux 上先验证「真连接 + 真数据」。
- 端到端测试可以直接复用现有 API 测试工具和临时数据目录，UI 进程与 Hub 进程可分别重启。

代价/风险：
- 需要新进程生命周期：谁启动/停止 Hub、如何单实例、如何在窗口关闭/崩溃时处理后台工作。当前 Windows 是一个进程、关闭窗口即退出，Linux 桌面则保持后台服务；语义要先选。
- 需要一个不泄露令牌的交接方式，并让 UI 访问含全部能力的本机 API；这比同进程 Gateway 扩大了令牌的暴露面（即便仍是同用户）。
- 在当前手机上，Hub 是 JNI 库、常驻于 Activity 进程；没有现成的独立 Hub 进程。若硬做 Android loopback，也要在同一进程内走 socket 并交接令牌，等于增加复杂度而非真正解耦。
- 每个请求都有 HTTP 序列化/调度开销；事件流仍要自己轮询。
- 实现两个 UI 进程切换回退比同一入口多一层进程管理。

**结论**：保留作桌面备选或测试对照；**不作为最终形态**。若首切片进度压力很大，可把 A 当作技术探针，但不能因此跳过 B 所需的 Gateway/Android 边界验证。

### 3.2 方案 B：同进程 Gateway + `client-core` + Slint（推荐）

**做法**：Hub 仍是唯一服务所有者。`client-core` 是 UI 无关的客户端状态层/编排层，定义 `Gateway` 端口并实现「快照 + revision 长轮询 + 状态归并」；`client-slint` 只是 Slint 组件和 UI 线程适配；`apps/hub` 增加 Gateway 实现，复用第 2.1 节那条完整的客户端命令分派路径。平台入口只负责把进程生命周期、窗口/Activity、平台系统能力和 UI 事件接起来。

优点：
- 所有业务逻辑、工作区路由、草稿归属、撤权/撤销、执行确认、远端 TLS 连接仍只写一次、在 Hub 内；不复制数据库与协议。
- 没有新的网络监听或令牌暴露给 UI。Slint UI 和 Hub 同进程，天然适合 Android 的 JNI/Activity 模型，也适合桌面单二进制。
- `client-core` 可在无 Slint 的纯 Rust 测试里跑完整的状态与错误路径；Slint 可以用官方 testing backend 做无显示器的标签/动作测试。
- 保留 loopback 服务给旧 React、OAuth 回调、下载/导出等，不破坏回退与现有测试。

代价/风险：
- 需要在 Hub 内抽一个可复用的 Gateway 入口，并保证它和 HTTP 入口共享同一套限制（不能让 in-process 绕过远端路由、`x-workspace` epoch 或 ChatGPT 权限限制）。
- Slint UI 的崩溃/panic 会与 Hub 同进程退出（当前 WebView 窗口也同进程；可用独立回退进程兜底）。若以后证明桌面需要强隔离，可把 `client-slint` 放回独立进程（方案 A 的适配器），而不是重写业务。
- 首发编译时间、二进制体积和依赖面增加；需要处理跨平台依赖与发布。

### 3.3 方案 C（否决）：Slint 直接实现远端设备 TLS/配对协议和本地数据库

该方案需重做 TLS 证书校验、邀请/扫码确认、每设备凭据、重连、撤权、远端工作区路由、所有本机草稿和文件传输语义。它不是「新 UI」，而是第二个客户端服务；安全面、测试矩阵和回退都会指数扩大。**不采用**。

### 3.4 推荐及必须保持的不变量

选 **方案 B**；把方案 A 视为可替换的 `Gateway` 实现/测试对照，而不是数据路径。无论实现如何，保持：

1. **单一服务所有者**：一个数据目录同时只有一个 Hub（`active.lock` 不绕过）；UI 不持久化业务数据、不直接访问 SQLite 或密钥文件。
2. **单一命令分派**：HTTP 与 in-process 共享同一个顶层命令分派（即当前 `server.rs` 的 `handle` 承担的那层分派与限制）；不能新建一个「只有 UI 能走的快捷路径」。
3. **单一 revision 真相**：快照是 authoritative；UI 只把自己未提交的输入、焦点等存为本地状态。
4. **界面最小权限**：Slint 层只拿得到 `client-core` 的 DTO 与 Gateway 端口，不链接 `agent-storage`、`agent-providers` 的内部密钥 API；模型密钥、ChatGPT 授权、设备凭据、配对码不作为可渲染状态。
5. **loopback 保护不削弱**：Host/Origin/Bearer 检查保持原样；不增加绕过认证的本机端点。

## 4. 推荐架构：crate、进程与数据流

### 4.1 总览

~~~text
桌面/Android 主线程（UI 线程）              客户端运行时（Tokio 工作线程）               Hub（同一进程）
┌─────────────────────────────┐   Intent   ┌───────────────────────────┐  await  ┌──────────────────────────────┐
│ client-slint                │ ─────────▶ │ client-core               │ ──────▶ │ Gateway（apps/hub 内）        │
│  Slint 组件 / VecModel /    │            │  状态 reducer、单飞刷新、  │          │  → 现有 client_action 顶层分派 │
│  ListView / 焦点 / 可访问名 │ ◀───────── │  长轮询、防抖、epoch 校验  │ ◀────── │  → Store / Links / clock ...  │
└─────────────────────────────┘  UI 补丁   └───────────────────────────┘  结果    └──────────────┬───────────────┘
         ▲ invoke_from_event_loop / Timer 拉取、合并                                       │ 保留
         └───────────────────────────────────────────────────────────────────────────────●─ loopback HTTP /api
                                                                                         ├─ /auth/*（OAuth 回调）
旧 React 回退界面 / 浏览器 ←────────────────────────────────────────────────────────────┘  ├─ 下载/导出/播放/备份
                                                                                            └─ WebView2 / WebView 的兼容入口
~~~

### 4.2 crate 与依赖边界（建议命名，实施时可微调）

| 建议位置 | 责任 | 明确的禁止 |
| --- | --- | --- |
| `crates/client-core`（包名如 `agent-client-core`） | 与 UI 无关的 DTO/snapshot、`Intent`、reducer、单飞刷新、revision 长轮询调度、错误分类、epoch 失效、操作结果合并、后续草稿/上传等编排。可用 Tokio。 | 不依赖 Slint；不依赖 `agent-hub` 内部类型；不依赖 `agent-storage`、`rusqlite` 或 providers 的密钥类型；不持有窗口句柄。 |
| `crates/client-slint`（包名如 `agent-client-slint`） | `.slint` 组件、设计基本件、`ModelRc`/`VecModel`、UI 线程事件桥、焦点/键盘/读取顺序、可访问属性。 | 不发起网络请求、不读文件/数据库/密钥、不阻塞、不直接依赖 Hub。只吃 `client-core` 的快照/补丁并发出意图。 |
| `apps/hub` 内新增 Gateway 模块（如 `src/client_gateway.rs`，可先私有） | 实现 `client-core` 的 `Gateway` 端口；解析当前 workspace（本地/远端）为明确句柄；复用 `App::client_action` 顶层分派、路由、`App::changes` 等。 | 不复制业务逻辑；不生成假 `HeaderMap` 来碰运气；不向 UI 泄漏 `Store`/`Links` 的可变引用或秘密。 |
| 平台壳（Windows/Linux 原生入口；Android NativeActivity 的 cdylib 入口） | 启动 runtime/Hub、构造窗口/Activity 生命周期、把 `client-slint` 与 Hub Gateway 接起来；平台文件选择/通知等桥。 | 不承载业务状态机，不写 SQL；只做平台适配。 |
| `apps/client`（旧 React）与现有 `apps/android` Java 宿主 | 回退/对照；现有 APK 仍可工作。 | 迁移期间不改新功能；只在确认要删除的旧功能上做收口，不新增并行需求。 |

依赖方向建议：`platform shell → client-slint → client-core → agent-protocol`；`apps/hub → client-core`（实现 Gateway 端口），`client-core` **不**依赖 `apps/hub`。这样 UI 与状态层可以单独用 fake Gateway 测试，Hub 也可以在没有 Slint 的服务器构建中使用。第一切片可以先用两个新 crate 的简单结构（`client-core` 内的 state/runtime 模块），不要为拆 crate 而拆 crate；但边界必须从第一天起成立。

建议第一切片不要急着把 Slint 加入 `apps/hub` 的默认依赖图，而是新建一个可选的原生入口（独立 bin、feature 或单独开发构建都行），由它链接现有 Hub 库和 `client-slint`。这样默认发布物与旧 CI 不受影响，失败可直接不发布该入口。等切片通过后再决定合并方式。

### 4.3 怎么复用现有 Hub、数据库与认证

**数据库**：不迁移 schema，不复制表，不在 UI 做存储。`client-core` 的读请求只产生 `overview`/`thread` 等命令，写请求只产生已有的 `send`/`save_draft`/`edit` 等命令；业务校验在 Hub。第一条切片只涉及已有命令，预计不改 `crates/storage`。如果某功能确认后确实需要 Hub 改动：单独作为「破坏性门槛」评审，不能和 UI 切片混在一起顺手改。

**工作区**：旧 React 用 `deviceApi({op:"current"})` 得知当前工作区，再在请求中带 `x-workspace`（`api.ts:60-74`；实际 workspace id 可能是本地空 id，也可能是远端 host id）。in-process 版本不应伪造这个字符串，而应在 Gateway 构造时取得 Hub 的 workspace 状态快照：`{ kind: Local | Remote(host_id), epoch }`。每个异步操作都带 epoch；结果回来时 epoch 已变就丢弃。切换/返回本机时的处理要和旧 React 的 `STALE`/`joiningWorkspace` 语义等价（参考 `proxy.rs:97-108`、`workspace.ts:394-399`）。

**建议的 Gateway 入口**：把现有 `App::client_action(&HeaderMap, Value)` 中「从 HeaderMap 解析 workspace → 路由 → 分派」拆出一个内部函数，例如 `client_action_in(workspace: WorkspaceId, command: Value)`。HTTP 包装只负责认证和从 `x-workspace` 得出 id；in-process 调用从受信任的 `ClientSession` 取得同一个 id。**不要在 UI 或 Gateway 中手写特例清单**。由于 `server.rs:144-156` 还在外层处理了 ChatGPT 浏览器动作，in-process 也需走一个共享的顶层 dispatcher（或把该逻辑下移到共享函数），让权限拒绝和错误映射一致。

**认证与凭据**：in-process 的「认证」就是调用者本来就在这个受信任进程内，不存在把 session token 暴露给 UI 的步骤。但：

- Gateway 不是公开 API：不导出可被 WebView/JS 调用的路由或函数，不把内部对象暴露到窗口桥；旧 WebView 继续走带令牌的 HTTP。
- UI 只拿 `overview` 等本来就脱敏的返回（例如服务只给 `has_key`，不给密钥；`ServiceInput` 文档也明确不能派发 Debug/Serialize 敏感字段）。设置服务等后置功能若需要输入密钥，使用 write-only 方法：`Zeroizing`/尽早清零、不进入状态快照、不进日志/错误串、不重渲染。
- 远端连接、设备凭据、ChatGPT 授权、配对码、签名私钥都留在 Hub/平台层；`client-slint` 的依赖图里没有它们。
- 不能因为「同进程」就省掉对 `STALE`、撤权、过期、错误分类的处理；响应可能出现在切换工作区之后。

**保留的 loopback 用途**：即使普通命令走 in-process，仍保留 `App::start` 的 HTTP 服务：旧 React 回退窗口、浏览器 OAuth 回调 `/auth/*`（依赖当前 `origin` 和用户浏览器）、`/api/download`、`/api/export`、播放票据、备份、移动更新等端点。第一切片不需要重写这些；大型二进制传输与媒体播放不应为「统一接口」强行改成 JSON。后续可以在 Gateway 后加流式/一次性票据适配，但保持现有 HTTP 路径可用。

### 4.4 统一 API 与事件流

**一个模型、两类入口、一个游标**：

1. 界面/`client-core` 启动时绑定 workspace epoch，向 Gateway 请求 `overview`；若当前有打开对话，再请求 `thread(id, watch)`。两个快照回来时，按旧 React 的规则设置 `cursor = min(overview.revision, thread.revision)`（没有 thread 时用 overview）。旧 React 的 `workspace.ts:324-367` 有现成的合并细节（`mergePages`/`mergeRuns`）。
2. `client-core` 调用 `wait_revision(after=cursor, epoch)`。实现直接复用 Hub 的 `App::changes`（本地 `watch`/远端 `/v1/changes`），只把 HeaderMap 换成 epoch 绑定的会话；**不要另建一条只在本地生效的 watch，否则已连接远端工作区的 revision 会收不到**。
3. 返回新 revision 后，将该 epoch 内的概览/当前对话标为失效并单飞刷新（同一 workspace 同时最多一个 `overview` 和一个 `thread` 请求）；应用结果前再次检查 epoch 和游标。把 `cursor` 更新为最新，再循环轮询。可以沿用约 45 ms 的节流；原生版的阈值应由实测输入延迟/CPU 决定，不能照搬成硬编码承诺。
4. 错误统一分类：`ConnectionError` → 显示重连中、按退避（参考 1.6 s）重试并重新取快照；`AccessLost`/`PairingRevoked`/`ExpiredError`/`STALE` → 结束当前工作区读取，回到可恢复状态或本机选择；业务错误只影响对应操作并保留草稿。
5. 命令结果（如 `send` 返回的 `Sent`）先用来完成导航、确认发送和清理对应草稿；不要凭返回结果手拼整个对话，最终以随后刷新的快照为准。若发送响应丢失，**重复提交必须沿用同一 `request` id**（旧 `composer.tsx:408-438` 和 Hub 的幂等语义），不能在重试时换新 id；必要时先刷新确认是否已成功。

**事件流边界**：`/api/changes` 只给 revision；`overview`/`thread` 才是数据。首版不要新增 SSE/WebSocket/推送协议，也不要假设模型生成是逐 token 传给界面的；目前它体现为「revision 变化 → 线程快照变化」。如果后续实测证明长对话以完整快照刷新造成 CPU/带宽/电量问题，再在 `ChangeFeed` 后面加一条可选的、带 `revision` 的推送实现（例如 in-process 广播或带认证的 SSE），并满足：从 `after` 可恢复、缺口/重连退化为完整快照、每 workspace 单调序号、背压只丢中间快照不丢终态、切换 epoch 即失效。这是后话，不放进第一切片。

**类型与合同**：

- 不把 `apps/client/src/schema.ts` 手抄成第二份 Rust 类型。能从 `agent-protocol` 复用的记录直接用；`Overview`、`Thread` 这类目前由 Hub 拼装的值，逐步在 `client-core` 定义只读 DTO，或下沉到共享协议模块，以 Rust 类型为准。未迁移命令可以暂时通过单个 typed gateway 方法转到内部 `Value`，但 UI 组件不能直接拿到任意 JSON 去猜字段。
- 每个要用的命令写往返合同测试：真实 Hub（临时数据目录）产生的响应必须能被客户端 DTO 解析；HTTP 入口和 in-process 入口对同一命令给出语义一致的结果（忽略时间戳/随机 id 的规范化后比较）。字段新增应向下兼容。
- UI 能调用的命令是明确的、逐功能开放的 allowlist（比如第一切片只有 `overview`、`thread`、`send`、`change` 及相关 `current` 查询）；不要给 UI 暴露一个 `execute(any json)` 的万能入口。

### 4.5 状态划分与 UI 模型

- **服务端真相**：工作区信息、`overview` 空间列表/默认模型、当前 `thread` 的消息/运行、服务列表等，只由快照更新。
- **本地 UI 状态**：当前打开的对话、抽屉/面板栈、焦点、选中项、滚动锚点、输入框尚未提交的文本、正在输入法的 preedit 等。不能被 fresh snapshot 覆盖。旧 React 用组件 state/ref 做的导航与草稿 `slots` 提示了这条界线（`workspace.ts:77-290`）。
- **在途操作**：每个空间一个 `pending send`（request id、文本快照、状态）、错误提示、待确认的模型服务转交等。先显示本地 pending 只用于「正在发送」占位，最终消息由快照接管；不能伪造 assistant 完成。
- **列表模型**：消息按 id 建索引，视图模型只保留展示行；新快照按 id 增量更新 `VecModel`（或自定义 `ModelNotify`），不要每来一次 revision 就把整个 `Vec` 清空重建。项目列表同样只做必要行变更。长对话要固定「用户正在看的锚点」；有新回答时不能强制把阅读位置推到底部（这是后续对话/阅读功能的明确验收项，不是第一切片顺手解决的）。
- **草稿保存**（后续功能）：沿用 Hub 的 `save_draft` 语义；客户端本地按空间保存未提交输入，防抖串行写入，页面隐藏/退出前 flush；写入失败不能假装成功。第一切片只需要保持稳定 `request` id 与「失败不清空输入」，不需要做完整草稿恢复。

## 5. 线程、事件循环与异步模型

### 5.1 谁在哪个线程

| 地址 | 内容 | 规则 |
| --- | --- | --- |
| 主线程（UI） | Windows：winit 事件循环；Linux：winit X11/Wayland；Android：`android_main` 经 `slint::android::init` 后的 Activity 主线程 | 只创建/修改 Slint 组件、模型和窗口；回调必须立即返回；不做阻塞 I/O、不 `block_on`；不把 Slint 对象（`Rc` 等）送进 Tokio 任务。 |
| 现有 Tokio 运行时（3 线程） | Hub 后端、Gateway 异步调用、`client-core` actor/轮询器 | 现有 `App::start` 后后台任务继续跑；DB 用原有 `spawn_blocking`。Gateway 调用是 async；不把锁持有跨 await；不直接触碰 UI 对象。 |
| 平台/后台服务 | Android `InboxJob` 等；不算 UI | 仍由现有系统机制唤起同一 Hub 启动路径。UI 不可见时停止高频 UI 轮询。 |

### 5.2 线程桥与背压

- **UI → runtime**：Slint 回调只做参数检查后，把 typed `Intent` 放进有界 `mpsc`（或调用 runtime 的 `Handle::spawn`），立即返回。发送按钮的 disabled 状态/「正在发送」由状态层驱动。
- **runtime → UI**：只传拥有数据的 `UiUpdate`（快照/补丁/错误/终态）和 `Weak<AppWindow>` 更新入口。用 `slint::invoke_from_event_loop` 回 UI 线程；每个 token 一次回调在流式时会过量，建议运行时只把「有更新」写进有界邮箱，并在 UI 线程用 `slint::Timer`（约 16–33 ms 批量拉取）合并应用；或在回调里 drain 邮箱。合并只能丢掉可被后续快照覆盖的中间状态，**不能丢终态/错误**；队列满时置 `resync_needed`，下次拉完整快照。
- **单飞与取消**：每个 workspace/资源一个刷新任务和 generation；新请求使旧结果作废，旧响应不写状态。对话切换要取消/忽略旧 thread 的刷新和轮询。可以使用 `AbortHandle`/drop future；不要仅依赖网络超时。
- **不要跨 await 持 UI 状态**：所有状态由 `client-core` 的单个 actor/状态所有者拥有；UI 线程只读投影。不要让两个线程同时改同一个 `VecModel`。
- **背压**：如果 revision 变化非常快（模型连续写入），合并连续失效为「一次刷新」，避免刷新风暴；输入优先于后台解码。大文件上传、缩略图解码、全文解析等后续功能必须在 runtime/阻塞线程，完成后只回结果。

### 5.3 启动、退出和 Android 生命周期（骨架）

**桌面启动顺序**：
1. 主线程先解析参数、定位数据目录；建现有的 Tokio runtime；`block_on(App::open(...))` 和 `block_on(App::start(...))`（保留本机 HTTP，因 OAuth/回退等仍需要）。
2. 在 UI 线程构造 Gateway 会话、`client-core` actor 和 Slint 窗口；绑定事件通道；窗口先显示 loading/空状态，异步请求由 Tokio 执行。
3. 进入 Slint/winit 事件循环。不能先跑一个会阻塞的 event loop 再用 `block_on` 等 UI；也不能在 UI 线程里等 Tokio。
4. 窗口关闭/退出时先停 UI，再通知 actor 停止轮询；需要保存的草稿按功能要求 flush；等正在进行的写事务收尾后退出 runtime，释放 `active.lock`。具体「关闭窗口是否退出后台服务」是平台产品决定（Linux 以前保持服务，Windows 以前退出）。

**Android 启动**：`android_main` 里必须先 `slint::android::init(app)`，然后才能进入窗口/事件循环。Hub 的启动（Keystore 取密钥、打开数据库）可能失败且不应卡主线程：先在 UI 线程显示可恢复的启动页，另起 Tokio/工作线程调用共享启动路径（必须与现有 `MainActivity.startFor` 使用同一个 Hub/锁，不能两次初始化），成功后把 Gateway 交给 actor，失败显示原可恢复错误（「检查存储空间/应用版本」等）而不是崩溃。`LocalKey.load` 属于 Java 层，新的入口需要可用的 Java 辅助或 JNI 启动；这应作为 Android 可行性探针的一部分。

**Android 暂停/恢复**：通过 android-activity/winit 生命周期事件感知 `onPause/onStop/onResume`。不可见时停止 UI 轮询/输入法相关刷新、把该保存的草稿 flush；恢复时先获取新快照并重建当前对话再恢复轮询，不重放旧输入操作（特别是外部副作用：发送、确认执行）。`InboxJob` 等后台扫描不依赖 Activity 可见。

### 5.4 Slint 模型与长列表注意事项

- 只把展示所需的字符串/状态放进 Slint 模型；不要每行绑定一个会触发 I/O 的回调。过滤/排序放在状态层或异步端，避免在 `.slint` 表达式里做 O(n) 重算。原型直接在 `filter-changed` 回调里全量过滤 300 项是演示做法，不能原样推广到大对话。
- `ListView` 可虚拟化行，但只渲染可见项；焦点恢复、可访问性树、选中项和滚动锚点的行为要单独测试，不能假设原型滚了 300 行就等价于可访问/可键盘操作。
- 更新模型优先按 id 修改受影响的行；整表替换仅在切换空间、筛选条件改变或确实收到完整新数据时做。输入框绑定 input 事件时避免反馈环（设置 text 又触发 edited）。

## 6. 中文输入、字体与可访问性验证

### 6.1 为什么这是 go/no-go，而不是收尾润色

旧 React 依赖浏览器成熟的中文 IME、焦点、文本选择、屏幕阅读器语义和 CSS 可访问性；Slint 自己实现这些。阶段 0 没有验证真实 IME，也没有屏幕阅读器证据（`docs/slint-migration.md:30-33`）。产品要求已经写明键盘、返回和读屏名称同样检查（`交付规则.md:22`）。因此：**在相应平台没有实测证据前，只能标「未验证」，不能说「Slint 已支持中文/无障碍」**。

### 6.2 中文输入（IME）验证矩阵

- **Windows**：Microsoft Pinyin（以及至少一个第三方，如搜狗拼音或 RIME，若时间允许）；测试预编辑串/候选窗、数字选词、翻页、空格/回车上屏、Esc 取消、退格删除未上屏编码、中英切换、标点。多行输入框要分别验证回车上屏与 Shift+Enter/发送的预期行为。
- **Linux**：Wayland（GNOME/KDE 的 text-input 协议）和 X11 各至少一种；输入法取 fcitx5 与 ibus 之一或两者；同样走预编辑、候选、提交与取消。不要只用 `xdotool type 中文`（那是直接注入字符，不能证明 IME 合成可用）。
- **Android**：Gboard 拼音/AOSP 拼音等真实软键盘；验证候选、拼音组合中退格、上屏后文本、软键盘弹出时输入栏不被遮挡（`adjustResize`/insets）、横竖屏/分屏恢复、软键盘 Enter vs 发送按钮、中文/英文切换。`adb shell input text` 同样不能替代真实输入法。
- **具体要测的状态**：聚焦/失焦、切换输入框、粘贴、长文本换行、选择/光标移动、全选删除、清空后发送、发送后输入框复位、组合期间模型更新/滚动不能打断 preedit、草稿保存与恢复。
- **自动化边界**：`PA_SLINT_SELF_TEST` 式的直接调回调或 `i-slint-backend-testing` 的 `set_value` 只验证逻辑，不计作 IME 证据；自动化的系统键盘事件（例如 Windows SendInput 配合已安装的微软拼音、Android 用模拟器窗口里的真实软键盘）可以做回归，但必须在记录中写清输入法名称/系统版本，保留人工复测。

Slint Android 后端自带一个编译进 APK 的 Java 输入法辅助（官方 crate 说明提供预测文本、自动纠错、中文/日文 IME 组合、原生选择手柄与剪贴板菜单）；这提高可行性，但仍需我们在目标手机上验证其 Java helper 能被打进当前手工 APK、以及真实 Gboard 中文表现。桌面 winit 的 IME 支持属于 Slint/winit 后端能力，不保证在 Wayland/X11 每个输入法组合都一致。

### 6.3 字体、排版与高 DPI

- 原型硬编码 `Microsoft YaHei UI` 只在 Windows 可用；Linux 精简安装和不同 Android ROM 的默认字体覆盖不同。必须决定：依赖系统字体并在缺失时明确提示，还是为跨平台打包一份许可兼容的中文字体。若打包字体，要单独记录字体许可、体积和缺字回退顺序；在 320 像素窄屏与 200% 字体缩放时检查不截断关键操作。
- 验证 CJK 字重/斜体、中英混排、长 URL/代码换行、emoji、全角标点、组合字符；高 DPI（Windows 100/150/200%，Linux 缩放，Android 各 density）下文本测量与鼠标命中一致。

### 6.4 可访问性（读屏、键盘、焦点）

**设计/实现要求**：

- 每个可操作控件有 `accessible-role`、`accessible-label`/必要描述；自定义行的打开/选择动作要暴露可访问默认动作；装饰性图标不进入可访问树；状态提示/错误使用可被读屏获知的状态或标签。
- 键盘可达：Tab/Shift+Tab 顺序、Enter/Space 激活、Escape 逐层后退、焦点可见、模态框的焦点圈定与恢复。对话消息列表应按阅读顺序暴露角色/名称，虚拟化列表滚动后焦点不能丢。
- 触摸目标：手机 320–430 像素宽下主操作约 44 像素、按钮不折成两行（`交付规则.md:22`）；宽屏与窄屏布局不能靠缩小热区解决。

**验证矩阵**：

| 平台 | 自动化/半自动 | 真人/系统读屏 | 需记录 |
| --- | --- | --- | --- |
| Windows | UI Automation 树导出（Inspect.exe 或等价工具）；Slint testing backend 的 accessible label/action 测试 | Narrator 与 NVDA 至少各一个完整任务：进入对话→读消息→输入→发送 | Windows 版本、读屏版本、可访问树快照 |
| Linux | AT-SPI 树（Accerciser/atspi 工具）；Xvfb/Wayland 下的无头/有头运行 | Orca | 桌面环境、AT-SPI 总线结果、Wayland/X11 |
| Android | 若后端暴露可访问节点，用 UIAutomator/TalkBack 节点树检查；否则记录缺口 | TalkBack 真机/模拟器；基本导航、消息朗读、发送 | Android 版本、Slint 1.19.1 后端是否提供节点 |

**Android 无障碍特别警示**：本轮检查本机缓存的 `i-slint-backend-android-activity 1.19.1` 源码/清单时，没有找到 accessibility 或 AccessKit 集成（只有无障碍设置相关的注释）。官方 Android 指南也没有承诺 TalkBack。如果目标要求 Android 读屏对等，这可能是**阻断级缺口**：要么确认上游可用路径/升级版本，要么自研 Android 可访问节点桥（成本与维护风险高），要么由用户明确接受 Android 暂不满足该项并调整「对等」的验收定义。不能在计划里假定它自然可用。

另：`slint` 1.19.1 的默认 features 含 `accessibility`，若为体积裁剪 features，桌面构建必须保留它；Android 后端是否消费这个 feature 仍以探针为准。

**测试工具**：Slint 官方 testing backend 是「preliminary」API，要求与 Slint 精确同版本；它能在无窗口环境模拟窗口系统，按 accessible label 找控件、调 accessible 默认动作、模拟点击（`ElementHandle`），适合 CI 中测 UI 语义和逻辑；但它不渲染真实像素，字体度量固定，不能替代真实读屏/IME/平台的验证。可使用其 `init_no_event_loop`（纯单元）或 `init_integration_test_with_system_time`（带事件循环）并按需固定时间；不要把这些测试称为「读屏通过」。

## 7. 平台宿主与打包

### 7.1 Windows（建议最先做完整切片）

- **窗口/事件循环**：新原生入口在 UI 主线程运行 winit/Slint；现有 Tao+Wry `windows::window` 留给回退。不要让两者同线程同时运行；切换用独立进程/重新启动，先释放 `active.lock` 再开另一种 UI。
- **打包**：当前 Windows 安装包依赖 WebView2 运行时，内含 `personal-agent.exe`；需要把新入口作为同一安装包内的可选/默认 UI 或独立 dev exe。第一切片可不进安装器，只产出验证用可执行文件。确认关闭窗口/后台任务/托盘或通知的语义；当前 Windows 关闭窗口即结束进程。
- **验证**：Windows x64 真机上的进程级测试（真实窗口）；ARM64 只能先交叉编译，必须标明未真机验证。现有 `--check-ui` 基于 WebView 的 IPC，不适用于 Slint；需要新的 native 就绪信号/自动化入口，同时保留旧 `--check-ui` 直到旧 React 删除。

### 7.2 Linux

- 原生窗口选 winit；同时启用 Wayland 与 X11 相关能力并分别验证。无图形会话时保留现有 headless/服务模式：新原生 UI 只适用于有显示服务器的桌面场景；不要破坏 `--headless`、`--ready-file`、`--stop` 和 systemd 管理路径。
- **发行风险**：`tools/build-linux.sh` 当前产出 musl 静态目标；winit 图形后端与 X11/Wayland/GL 系统库、字体/输入法库未必能保持同样的单文件承诺。必须单独立项验证：Ubuntu/Debian/Fedora 的 X11 与 Wayland 会话、最小安装的依赖、动态库/许可/体积。可能需要区分「无界面服务器发行物（保持现状）」与「带原生 UI 的桌面包」，这是需要用户确认的产品取舍。Linux ARM64 的 GUI 需真机或完整虚拟机证据，QEMU 用户态只能证明逻辑/二进制。
- `xdg-open` 仍用于打开 ChatGPT 授权链接；本次迁移不能假定原生窗口替代浏览器回调。multi-instance 的单实例锁/抽象套接字 reopening 语义要重新确认。

### 7.3 Android（工作量最大，先做可行性探针）

官方路径要求（见 Slint Android 指南）：库 crate 输出 cdylib，`android_main(app: slint::android::AndroidApp)` 中 `slint::android::init(app)`，启用 `backend-android-activity-06`，Activity 必须是 `android.app.NativeActivity` 或子类；`minSdk` 26 与当前一致；预构建 Skia 需要 NDK r30+（当前默认 `30.0.16248370` 是 r30，表面匹配，但要在本仓库构建链验证）。当前 `tools/build-android.ps1` 没使用 Gradle，需手写/扩展现有 aapt2/d8 流程以：新增 `libagent_slint.so`（含 `android_main`）、manifest 的 NativeActivity + `android.app.lib_name`、Slint 构建产生的 Java IME helper `classes.dex`（现在脚本只打自己的 `classes.dex` 和两个 `.so`）、处理多 dex/资源/主题/启动图标。Slint 的 Java helper 是自动编译内嵌到 crate 构建产物的，不确认能直接拼入当前手工 APK 前不能许诺可用。

**不能复用的现有 Android 能力（需逐个接线）**：

| 旧实现 | 迁移注意 |
| --- | --- |
| JS 桥 `PersonalAgent` + `MainActivity` WebView 生命周期 | 全部删除后，原生入口通过 Rust ↔ Java 桥（JNI）或新的 Activity 实现获得结果；旧桥不能留作隐式依赖。 |
| 窗口 insets、软键盘 `adjustResize`、系统返回/预测性返回 | NativeActivity 没有 WebView 的 `window.agentBack`；接 android-activity 事件/生命周期，回退层级与 `moveTaskToBack` 行为重新验收。 |
| 文件选择/拍照/多选/受权 URI；`CaptureProvider` | 仍需 Java Activity 的 `startActivityForResult`/ActivityResult；NativeActivity 下的结果回传、进程被杀恢复、权限拒绝和取消路径都要重新实现并测试。 |
| 系统分享（`MobileShare`）和通知点击（`InboxJob`） | 仍是同一 App 进程的 Intent 入口；新 Activity 的 intent filter、冷/热启动、待处理分享和草稿时机要兼容。通知轮询本身可保留 Java。 |
| 语音识别/TTS（`MobileSpeech`）、剪贴板 | Activity 结果/回调改由原生层驱动；Slint 文本选择/剪贴板需验证。 |
| 应用内更新（`MobileUpdate`）和保存/导出 | 当前依赖 JS 传入 `origin/session` 用 HttpURLConnection；原生核心需经 Hub 取得等价凭据/票据，不能把令牌写日志。 |
| Keystore（`LocalKey`）和隔离计算（`CalculationService`/`IsolatedRunner`） | Keystore 是 Hub 启动的必需输入，新入口必须复用同一逻辑和同一数据目录；隔离计算继续是 isolatedProcess，不因 UI 改变。 |
| 版本码、签名、`version-code`、`allowBackup=false` | 保持同一签名与单调递增版本码；回退不能靠降级安装（见第 12 节）。 |

**同进程单实例约束**：当前 `agent_hub` 是 cdylib，通过 JNI 的 `startLocal` 在应用进程内建 `static LOCAL: Mutex<Option<(Runtime, Running)>>`（`android.rs:12-27`）。如果新的 NativeActivity 的 Slint cdylib 又静态链接一份 `agent-hub`，同进程就会有两个 Hub 副本/两把 `active.lock`/两个 runtime。必须确保应用进程只有一个 Hub 所有者：可以让唯一的 Slint cdylib 同时导出 `android_main` 与所需的 JNI 启动入口（旧 Java `startFor` 改加载同一个库），或者保留一个共享 Hub 库并由 JNI 返回 Gateway 句柄——具体方案要在 Android 探针里验证。无论选哪种，冷启动来自 `InboxJob` 的 `MainActivity.startFor` 路径必须仍工作。

**探索顺序建议**：在投入完整 Android UI 前，先做一个最小 NativeActivity cdylib 探针：能加载进现有 APK、调用 Keystore 启动同进程 Hub、显示 Slint 窗口、用真实 Gboard 中文输入一个 TextInput/LineEdit、看到 TalkBack 是否暴露节点、用 `adb` 取得截图，再把 Slint helper dex 纳入手工构建。若无障碍或基础文本输入不成立，先回到架构/需求层面决定，而不是继续堆 UI。

### 7.4 许可与依赖治理

- 一旦新原生入口对外分发，需按 GPLv3 组合分发处理：更新根 LICENSE/README 说明、第三方声明/许可清单与源码提供方式；保持自有 MIT 源文件的版权声明。新增的 Slint、Skia、字体、Rust 依赖都进 notices（现有 `tools/notices.py` 流程可扩展）。发布前由人工核对组合许可，不把「Slint 用 GPLv3」误写成整个仓库源码都变 GPLv3。
- 精确锁定 Slint 1.19.1（包括内部 crate 的 `=x.y.z` 约束所在锁文件），升级需单独立项跑完整平台/IME/可访问性验证。当前根 rust-version 1.100，Slint 1.19.1 的 crate rust-version 是 1.95，版本上可满足；但 Android 仍需 NDK r30/Java 21 现有环境配合。

## 8. 逐项迁移、测试与 CI 策略

### 8.1 每个功能先有一份可验收的「功能包」

逐项访谈后为每项写一个小节（建议 `docs/migration/features/<id>.md`，只在实际进入实现前列出），至少包括：用户目标与可见结果、范围内/外、平台、取消/离线/失败/过期行为、可访问性/键盘/窄屏要求、是否触及 Hub 数据或协议、验收证据、旧 React 的参考行为与已知矛盾点、决定不做的内容。状态建议：`未访谈 → 已确认 → 实现中 → 已验证 → 旧入口可删`。没有「已确认」的项，不得进入生产 UI（包括不因为旧版已有就自动搬）。

「对等」是通过确认后的验收项定义，不是逐像素复刻旧 React，也不是保留旧版所有 bug。旧 React 的 164 项本地回归给出的行为是线索：哪些仍然需要，由访谈决定。

### 8.2 测试层级（每项功能按风险选用，但至少覆盖正向、取消、异常）

| 层级 | 测什么 | 工具/环境 | 备注 |
| --- | --- | --- | --- |
| L0 编译 | Windows/Linux/Android 的 feature 组合能编译、无 warning；crate 依赖边界检查 | cargo check/clippy、`cargo tree` 检查 UI 不依赖 storage | 不证明运行可用。 |
| L1 状态机 | `client-core` 的 reducer、轮询合并、epoch、错误分类、发送幂等/失败不清空输入 | 纯 Rust 单元/集成测试，fake Gateway + 可控时间/通道 | 不启动窗口；覆盖并发/stale/重复响应。 |
| L2 Gateway 合同 | 同一命令经 HTTP `/api` 与 in-process 返回等价；工作区路由、STALE、权限限制、脱敏字段 | 真实 `agent-hub` + 临时目录/合成数据 | 两种入口共用测试套件，防止分叉。 |
| L3 Slint 语义 | 组件标签、可访问角色/动作、焦点、禁用态、回调和 ViewModel 映射 | `i-slint-backend-testing` 固定精确版本，无显示器 | Preliminary API；不验证真实字体/像素/IME/读屏。 |
| L4 真实进程/窗口 | 启动、打开对话、输入、发送、重启恢复、可选回退路径 | Windows 真实窗口自动化（UIA/截图等）；Linux Xvfb/Wayland 冒烟；Android 模拟器 adb 截图 | 使用真实二进制、临时数据目录和合成服务；不以 mock 完成宣称真实流程。 |
| L5 平台/人工 | 真实中文 IME、系统读屏、触摸/窄屏/返回、高 DPI、安装/升级/卸载、真实网络模式 | Windows/Linux 真机或完整桌面 VM；Android 手机/模拟器 | 记录系统/输入法/读屏版本与结果；未跑写「未验证」。 |
| L6 性能/回归 | 冷启动到可操作、输入延迟、长列表滚动、长对话流式刷新 CPU/内存、轮询空闲开销 | 固定数据规模的同功能对照 | 原型数字不可直接当全产品数字。 |

新 UI 的保存/覆盖逻辑必须测「请求已生效但响应丢失」等幂等场景；窗口切换/撤回权限必须测 epoch；所有写入类功能必须测并发/过期基线（沿用 Hub 既有的 `revision` 冲突语义）。UI 自动化优先用可见文字/可访问名称找入口（`交付规则.md:20`），再查内部状态。测试用临时数据目录、合成项目/文件/服务，不读真实模型密钥或在线账号；端到端对话可以用现有本地模拟服务，但结果要标明是模拟。

### 8.3 旧 Playwright 的位置

- 旧 Playwright 套件继续作为旧 React 的回退回归，直到旧界面退役；不要为了 Slint 改写或删除它，也不要宣称它覆盖新 UI。
- 新 UI 不共用 DOM 选择器；以访谈确认的用户任务重写场景。旧测试中的用例清单、边界/错误样本和临时数据构造方法可以当参考。只有当一个功能在双向（旧/新）都通过且确认要下线旧入口后，才删除对应旧用例/旧实现。
- 现有 Rust workspace 的 Hub/存储/领域/执行测试仍是对服务正确性的主要保障，不因换 UI 降级。

### 8.4 CI 的增量策略

**先让旧门禁保持不变，再逐步把新门禁提为阻塞**：

1. **阶段 0（现在）**：现有 rust/web/linux/release 工作流原样。不把 Slint原型或原生 UI 并入 `cargo test --workspace`，避免在一开始拖慢/弄坏旧发布。
2. **阶段 1（首切片开发）**：新增单独的原生工作区/CI job（例如独立 `native/` 清单或选择性 package），在 Windows 与 Linux 上跑 `client-core` 纯测试、`client-slint` 的 testing-backend 测试、clippy/fmt；Windows 上做一次真实窗口 smoke。因为 `i-slint-backend-testing` 是内部 unstable API 且要求精确版本，锁文件要固定，升级 Slint 时一起升级。Linux 真实窗口可用 Xvfb 或在有显示的环境执行；不需要 GPU 的测试优先用 software renderer，但另一项平台渲染冒烟要真窗口。
3. **阶段 2**：新增 Windows/Linux 原生进程 smoke 与截图/可访问性检查，只在相关路径变更时跑或设为 required check；现有 Playwright/旧发布 job 继续必须绿。Windows 可承担 Windows UI 自动化；Ubuntu runner 可跑 Linux 的 Xvfb 与 Android 模拟器可行性 job（是否可用 KVM 要提前验证）。当前 CI 没有 Android job，所以 Android 首轮证据来自本地/模拟器验收到记录，之后再加入 CI；不能默默把 Android 当已验证。
4. **阶段 3（提升默认后）**：新增原生 UI 的所需门禁（至少 Windows 默认平台为首发门槛；Linux/Android 各自在平台切默认前具备自己的门禁）；旧 React 的回退 smoke 也要保留，直到正式退出旧 UI。发布构建增加 GPLv3 资产/notice 检查和平台打包验证。
5. **性能 job**：固定数据集（如 300 项项目、长对话、大量流式 revision）可先 nightly/手动，稳定后设为相关改动回归；记录绝对时间的同时保存同机基线，避免拿阶段 0 只读数字当全产品预算。

CI 仍只使用合成数据和临时目录，不引入真实 API key 或未公开的个人数据；新工具不得在生产路径留下调试端口。若用 Slint 开发期 MCP 调试，只在本地显式启用，不加进发布构建。

## 9. 风险清单（按严重度与未知度排序）

| 编号 | 风险 | 依据/触发 | 影响 | 缓解/验收门 |
| --- | --- | --- | --- | --- |
| R1 | **Android 无障碍不可用或只能大改** | 1.19.1 Android 后端源码未发现 accessibility/AccessKit 集成；官方 Android 文档未承诺对话读屏 | 若读屏是硬要求，Android 无法按当前技术路线达「对等」 | 最早做 TalkBack 探针；与用户确认是否为阻断项；评估上游路径/自研节点桥的成本；未验证不得默认切换。 |
| R2 | **Android 宿主重写与手工打包** | 现为 Java Activity+WebView+JS 桥；Slint 需 NativeActivity；手工 aapt2/d8 无 Gradle；需打 Slint IME helper dex、lib_name、生命周期 | 排期大，可能卡在构建/权限/文件选择/更新 | 先做最小 NativeActivity+Keystore+Hub 单实例探针；逐项列 Java 能力迁移清单；保留旧 Activity 回退；模拟器+真机验证。 |
| R3 | **中文输入法质量** | 原型未验证真实 IME；winit 在不同平台/输入法/合成方式上差异；Android 软键盘/insets | 用户无法正常输入中文=直接阻断 | 第 6.2 节矩阵必须是人工/真实输入法验证；输入框/发送/草稿的组合前置测试；不把自动化注入当 IME 证据。 |
| R4 | **Linux 桌面发行形态变化** | 当前 musl 静态单文件/浏览器；winit 需 X11/Wayland/GL 系统库；ARM64 无真实 GUI 证据 | 包体积/兼容性/依赖安装退步，可能破坏服务器部署 | 先单独验证桌面包；无界面服务保持原路径；清晰区分两种发行物；目标桌面实测；Linux 默认切换前单独门槛。 |
| R5 | **富内容/旧能力无法由 Slint 现成组件等价承担** | Markdown、公式、PDF、图片、表格、代码块、网页预览等在旧 React 依赖 DOM/浏览器栈 | 若逐项确认要保留，原生渲染库选型/许可/性能未知 | 不在切片 1 混入；每个富内容项单独调研/原型/许可评审；提前告知用户「原生 UI 不等于全部已有能力自动可得」。网页预览另有调研任务。 |
| R6 | **Gateway 分叉或绕过安全/路由** | 现有 `client_action` 有远端代理、本机特殊命令、chatgpt 外层限制、workspace header 校验 | 数据写错工作区、撤销后仍操作、越权/泄密 | 共享同一 dispatcher；HTTP/in-process 合同测试；epoch+STALE 测试；禁止 UI 万能 JSON 入口；保留 HTTP guard 回归。 |
| R7 | **轮询/快照刷新撑不住长对话/频繁流式** | `/api/changes` 只有 revision，旧 React 每变一次重取 overview+thread；原生模型重建可能更贵 | CPU 高、输入卡顿、耗电 | 单飞/合并/增量模型；首版实测预算；必要时才加带 revision 的推送；等待/重连退避；空闲不 busy loop。 |
| R8 | **同进程 UI 崩溃拖垮 Hub/长任务** | 方案 B 同进程；Slint/自定义组件复杂度高 | 后台模型调用/执行随进程退出 | 阶段门禁的性能/稳定性测试；旧 React/旧进程回退；后续可按需把 UI 独立进程（Gateway 不变）；关键后台写入仍由 Hub 事务保证。 |
| R9 | **可访问性/键盘/高 DPI 的实现质量不足** | Slint 自定义组件需手写 accessible 属性；虚拟化列表焦点/可访问树另有坑 | 不满足产品要求，形似可用实则不可用 | 把第 6.4 节的 UIA/AT-SPI/TalkBack 检查设为逐项验收；无证据不标记通过；组件库级测试 + 真人读屏。 |
| R10 | **构建成本、版本漂移与依赖许可** | Slint 1.19.1 编译重、内部 crate 精确版本；新增 Skia/字体/图形依赖；GPLv3 义务 | CI 超时、跨平台构建失败、许可不合规 | 精确锁定；独立原生 CI 与缓存；升级单独评审；notices/GPLv3 文档入发布 gate；原型不直接成为生产依赖。 |
| R11 | **破坏性数据迁移让回退失效** | 旧程序不能读升级后的数据（README 已警告）；Android 版本码不可降级 | 回退会丢数据或无法安装 | 迁移期间不改 schema/协议；破坏性变更单列并先做备份/恢复/兼容验证；新版本内置旧 React 回退入口；Android 同版本内切换，不依赖降级。 |
| R12 | **范围膨胀与验收被低估** | 旧 React 有大量功能/跨平台交互；164 项 DOM 回归不可复用；逐项访谈还没有全部结论 | 长期无法交付默认切换 | 逐项确认、以垂直切片推进；每项有明确验收才做；不承诺「全部自动对等」；按平台分别 gate。 |

## 10. 建议的第一个可运行垂直切片（只建议，未实现、待确认）

**名称（暂定）**：S1「在既有本机对话里发一条纯文本，看到回复完成」。

**为什么选它**：一次穿过 UI 线程 → `client-core` → Gateway → 现有命令 → SQLite → 模型调用/后台写入 → revision 轮询 → 快照回 UI 的完整链路，能尽早验证架构最不确定的 in-process 边界；不牵涉配对、附件、富文本、设置、通知等大块功能。它也是旧版最核心的用户价值，访谈容易明确边界。

**前置（仍需访谈确认）**：

- 用户确认只做「已有本机工作区的既有对话，纯文本发送」这一项；首切片的 UI 只是最小可用原生界面，不要求最终视觉设计。
- 使用现有临时数据目录/合成数据；一个已配好可用模型选择（可用本地模拟服务）的测试环境。不读真实密钥。真实模型/账号不进入自动验收。
- 默认旧 React/现有发布路径不变；新入口只在开发构建/显式参数下启动。
- 只支持 Windows x64 作为切片完成平台；Linux 可提前编译但不计入此切片完成，Android 另做探针。

**流程**：

1. 以显式原生入口启动，同一进程打开现有 Hub 和新 Slint 窗口；进入已有的本机工作区（不做配对/首启/切工作区 UI）。
2. 从真实 `overview` 快照显示对话/项目名称列表；点开一条已有对话，用 `thread` 取最新一页并**纯文本**显示（可显示角色/阶段；不解析 Markdown、不加载附件/引用）。
3. 下方输入框支持多行纯文本与系统中文输入法；发送按钮仅在非空且没有在途发送时可用。
4. 发送走既有 `send` 命令：`space` 为当前对话，`choice` 来自该对话/全局默认的已配置选择（无模型选择器），`request` 使用稳定的新 id；不传附件、引用、web 等未确认字段。成功受理后清空该输入框并进入等待；失败时保留文本与 request id，显示可恢复错误。
5. 等待期间按 revision 刷新当前对话快照；assistant 的 running/complete 状态和正文更新能在同一窗口看到，不能重建整个对话或强制跳走用户已滚到上面的阅读位置（本切片可用简单跟随；若不实现阅读锚点，须明确列为后续项，不能假装已实现）。
6. 完成后重启原生入口，同一数据目录能再次看到已保存的消息。

**明确不在切片内**：配对/扫码/设备管理/工作区切换、首启引导、登录与 ChatGPT、模型/搜索设置、项目创建/管理、草稿跨重启恢复（只需发送失败不清空当前输入）、附件/图片/PDF/Markdown/公式/表格/代码块、搜索、笔记/引用/阅读位置持久化、目标/持续推进/后台执行确认、收件箱/提醒/通知、预览、备份/恢复、更新、语音/TTS/分享、Android UI 与 Linux 默认支持。任何一项都需单独确认，不得「顺手」带入。

**切片通过的最低证据**：

- 代码与测试：`client-core` 的 reducer/单飞/epoch/错误/幂等测试；Gateway 与 HTTP 的 `overview`/`thread`/`send`/`changes` 合同测试（真实 Hub+临时数据）；Slint testing backend 的输入框/发送按钮可访问名称与回调测试；一个 Windows 真实进程自动化：启动→列对话→打开→输入（可先用程序填文本）→发送→看到完成文本→重启仍在。
- 人工证据：在 Windows 上用微软拼音真实输入中文并发送（按第 6.2 节记录结果）；Windows UIA 树与 Narrator/NVDA 至少一次基本任务复测（未通过则列出具体失败，不能写「已验证」）。
- 安全/回归：不需要新令牌；未新开网络端口；旧 React 启动/既有 Playwright 相关冒烟保持绿；确认 `active.lock` 单实例和退出释放；确认失败不清空输入且不会重复发送。
- 回退：退出原生入口后能用现有方式重新打开旧 React 同一数据目录，原数据仍可读；如做不到则切片未达「可回退」门槛。
- 性能记录：冷启动到窗口可操作/到列表可用、发送后回复完成延迟、轮询空闲 CPU/内存；只记录，不拿阶段 0 数字冒充。

**如果在访谈中发现这个切片过大**：可以先做「只读探针」（打开既有对话并实时看到新消息，一次不写），但只把它算作技术探针；不要把只读探针当作已确认功能或对等证据。

## 11. 可并行分包与依赖

下表按建议首个切片及后续工作拆包；实施时可用团队任务板分配，**写入范围要事先分开**，不要让两个人同时改同一个 `.slint` 文件或同一 Gateway dispatcher。

| 包 | 独立交付 | 依赖 | 建议写入范围/注意 |
| --- | --- | --- | --- |
| P0 需求确认 | 首切片范围与逐项功能包、验收口径 | 无（lead/用户） | `docs/migration/` 的需求/访谈记录，不由实现者猜 |
| P1 契约与核心 | `client-core` DTO/Intent/Effect、reducer、轮询、epoch、fake Gateway；共享命令合同 | P0 范围；先冻结接口再并行 | `crates/client-core/**`、其测试 |
| P2 Gateway 接入 | Hub 内共享顶层分派、in-process Gateway、workspace 句柄、合同测试；保留 HTTP 回归 | P1 接口；与 Hub 维护者协调 | `apps/hub/src/client_gateway*` 及必要的最小重构、对应测试 |
| P3 Slint 视图 | `.slint` 页面/基本件、Model 适配、可访问性/焦点、UI 线程桥；可先用 fake snapshot | 与 P1 接口并行（用测试替身） | `crates/client-slint/**`、`ui/**` |
| P4 Windows 原生壳 | 原生入口、事件循环/启动退出、`--native-ui`（或独立 dev bin）、回退切换验证、NSIS 预留 | P2/P3 接线，P5 测试辅助可先用 fake | 新原生入口模块、构建脚本 |
| P5 测试/CI | 真实 Hub fixture、Windows 进程自动化、Slint testing 脚本、CI job、临时数据隔离 | 从 P1 起并行；首切片门禁 | `tools/native/**`（建议）、`.github` 新 job、测试文件 |
| P6 Linux 宿主/打包 | winit X11/Wayland、无界面保留、musl/系统库/字体验证、Linux CI | P4 的宿主抽象稳定后；可与 P7 并行 | Linux 专属宿主/打包；不抢 P4 Windows 入口文件 |
| P7 Android 探针 | NativeActivity cdylib、Keystore/Hub 单例、Slint helper 打包、真实 IME/TalkBack 探针报告 | 越早越好，独立 spike；不阻塞 P1–P4 | 新探针工程/清单；不把生产 Android 默认改掉 |
| P8 富内容与后续功能 | Markdown/链接、公式、PDF、图片/附件、表格、预览等逐项实现 | 每项 P0 确认；不要和首切片并行堆叠 | 每项单独目录/组件；网页预览另见专项研究 |
| P9 许可/发布 | GPLv3 组合声明、第三方 notices、发布/安装回退验证 | P4/P6/P7 产物；发布前必须 | 文档/许可/发布脚本，不动功能逻辑 |

**推荐并行节奏**：P0 完成后，P1 与 P3 骨架并行（P3 以 fake snapshot 驱动界面）；P5 同时搭测试夹具；接口冻结后 P2 与 P4 尽快接入；P6/P7 作为不同人员/agent 的独立风险探针，不争抢主切片文件。P8 必须等逐项确认且不阻塞小切片。任何跨包接口变更先改契约与合同测试，再改两端实现；同一文件单一 owner。

## 12. 可回退阶段与切换门槛

**总原则**：迁移期间只换 UI，不改 Hub 存储 schema 和当前协议。回退能力是每个阶段必须一起交付的功能，不是最后补的。旧 React 只做回退/对照，不继续加功能；但仍须保留其构建/测试直到正式退役。

| 阶段 | 用户可见状态 | 默认 UI | 数据/协议 | 回退动作 | 进入下一阶段的门槛 |
| --- | --- | --- | --- | --- | --- |
| S-1 冻结 | 0.16.16 不变；只读调研/访谈 | 旧 React | 不动 | 保留 0.16.16 发行物、校验和、源码/标签、当前用户数据备份 | 用户确认架构与首项功能；完成 Android/IME/a11y 风险探针计划 |
| S0 原型/探针 | 不计入产品版本；独立开发入口 | 旧 React | 临时/合成数据，不碰真实数据目录 | 不发布即天然回退 | 切片范围/验收确认；Slint 能进本仓库构建链 |
| S1 首切片（开发构建） | 显式原生入口；默认旧界面不变 | 旧 React | 同一 schema，只新增 UI 读取/发送；无迁移 | 关原生入口，照旧用旧 React 打开同一数据目录 | 第 10 节全部证据 + Windows 真实 IME/读屏复测 |
| S2 Windows 预览 | 安装包/选项中可主动启用原生 UI；默认仍旧 | 旧 React | 同一存储，无迁移；正式用户数据前要求已有备份 | 切回旧入口/旧版本运行；不把原生 UI 设默认 | 切片后逐项确认的功能清单通过；回退切换演练与旧回归通过 |
| S3 Windows 默认 | 新安装默认原生 UI；回退入口仍在同一签名版本内 | Slint | 仍不升级 schema；若必须改，单独评审+备份/恢复演练 | 同版本 `--legacy-ui`（例如）或设置切回旧 React；出问题不靠降级 | Windows 功能清单全通过；性能/无障碍/IME 记录；回退入口经过自动化验证 |
| S4 Linux | 图形桌面可选/默认原生（按平台 gate）；无界面服务路径保持 | Slint/Linux 或保留浏览器（待确认） | 无迁移 | 切回旧浏览器入口/旧版本；headless 不依赖原生 UI | Linux 桌面/X11/Wayland/IME/字体/发行包的实际证据；ARM64 真机或完整虚拟机 |
| S5 Android | 同应用内可先 opt-in 新 NativeActivity；默认旧 WebView | 旧 React → Slint | 同一包名/签名，版本码只增，不改数据目录/key | 新版本内置旧 Activity 回退（设置/启动开关）并重启进程；不能依赖版本码降级 | NativeActivity/IME/TalkBack/文件选择/分享/更新/Keystore 等逐项通过；APK 安装升级与回退演练 |
| S6 退役旧界面 | 用户确认的功能全部在新 UI 验证；平台默认已过观察期 | Slint | 如确有迁移，先完成备份/恢复/兼容验证 | 保留 0.16.16 安装包及数据备份说明；旧 React 源不再随新版分发 | 用户/lead 明确确认可以删除旧 React；许可/说明/测试同步收口 |

**回退机制的具体注意**：

- 同版本内的回退切换应有可观察入口（例如启动参数/「使用旧界面」）并在进入前尽量保存草稿；同一数据目录同一时刻只能一个 Hub（`active.lock`），因此切换要退出当前 UI/Hub 后重新启动另一种入口，不能并行开两个。Android 的 process/Activity 切换、Keystore key 和 `static LOCAL` 生命周期要专门实现和验收。
- 0.16.16 的「旧 React」是回退参照；若新版本已升级存储/协议，旧程序不能读新数据（README 已警告），此时不能把降级安装当回退。任何破坏性变更都要提前单独审查并写迁移/恢复验证；本方案建议第一条切片和之后相当一段迁移期都不触发。
- 回退入口本身要纳入测试：首选在 Windows/Linux 进程级自动切换演练；Android 至少安装/启动/切换 Activity/重启的模拟器实测。

## 13. 待确认事项（不阻塞本稿，但进入实现前需要答复）

1. 是否接受方案 B（同进程 Gateway + 保留 loopback 服务）为架构基线？是否同意用 `client-core`/`client-slint` 的依赖边界和单一命令分派作为硬约束？
2. 首项进入访谈/实现的功能是否就是「既有本机对话纯文本发送」？平台先 Windows x64 是否接受？
3. 回退入口的形态：同一新版本内置旧 React 切换，还是只保留 0.16.16 安装包？Android 不能靠降级安装，建议至少在该平台内置同版本旧 Activity 回退。
4. Linux 的发行取向：保留当前 musl 单文件服务器/浏览器，还是另出依赖系统库的原生桌面包？如果两者并存，各自的支持边界和渠道是什么？无界面服务器长期是否需要浏览器 UI？
5. 中文字体策略（系统字体 vs 打包字体）与体积/许可取舍；Windows/Linux/Android 各自读屏/IME 的最低验收范围和版本。
6. 富内容/浏览器依赖很强的功能（Markdown/公式/PDF/预览等）的取舍留给逐项访谈；本稿不预设全部保留，也不允许它们悄悄阻塞第一个切片。
7. 性能/资源门槛以何种同功能工作负载定义；是否接受先记录基线、再据实测决定是否需要推送式事件流。

---

**本稿核对的主要源码/配置**（相对仓库根）：`apps/hub/src/lib.rs`、`apps/hub/src/server.rs`、`apps/hub/src/devices/proxy.rs`、`apps/hub/src/commands.rs`、`apps/hub/src/desktop.rs`、`apps/hub/src/desktop/windows.rs`、`apps/hub/src/desktop/linux.rs`、`apps/hub/src/android.rs`、`apps/hub/src/android/runner.rs`、`apps/client/src/api.ts`、`apps/client/src/workspace.ts`、`apps/client/src/composer.tsx`、`apps/client/src/schema.ts`、`apps/android/src/main/java/io/github/ann5t/personalagent/MainActivity.java`、同类 Java 服务/清单、`prototypes/slint-native/*`、`.github/workflows/ci.yml`、`tools/build-android.ps1`、`tools/build-linux.sh`、`docs/slint-migration.md`、`docs/交付规则.md`、`docs/产品与交互.md`、`docs/开发与验证.md`。未修改上述文件。
