# 旧版网页预览、网页工程与设备现场：能力边界与无通用 WebView 选项

日期：2026-12-15。任务：`task-7`。代码基线：`slint-rewrite` 分支 `9f48552`（在 0.16.16 正式版和三条 Slint 迁移 ADR 之上）。

这是迁移研究笔记，不是已经把某方案做成原型的结论，也不是替用户决定需求。本次只读旧 React 客户端、Hub、Android/Windows 宿主和测试；没有改生产代码、没有读取密钥、没有 commit、没有运行安装或测试。外部事实在 2026-12-15 核对，链接见第 9 节。

标记约定：**[源码]** 本次直接读到的仓库实现或测试；**[外部]** 官方/一手外部资料；**[推断]** 由事实推出、未实测；**[未知]** 没有证据，需原型或决策。数字与限制都按 0.16.16 源码，旧 README/文档有几处已落后于代码。

---

## 0. 结论先看

1. **旧版不是一个“网页预览”，而是五件彼此不同的事**：静态阅读 HTML、单文件/回答 HTML 的一次性独立预览、文件夹导入后的网页工程预览、助手自动检查离线网页（`check_webpage`）、以及“设备现场”的独立浏览器/虚拟桌面。它们的技术边界、账号状态、持续时间、谁能操作都不同，迁移时必须分开问要不要。
2. **旧版的交互式网页预览本来就没有在当前客户端里嵌 WebView**。执行发生在另一台 Windows/Linux 电脑的 Hub 侧：用独立的无界面 Edge/Chromium 进程（CDP 管道）截图，客户端只显示 JPEG、发送受限的坐标/键盘输入。所以“Rust + Slint 客户端不用通用 WebView”是可行的——这条路就是旧架构本身，需要保留的是宿主侧浏览器与输入/安全协议，不是 Slint 里的 WebView。
3. **Android 在旧版从来不是网页预览/设备现场的宿主**。它只读静态文字，或作为查看器/操控端接收主机回传的帧；没有本机 HTML 执行预览。若保留“手机离线自己运行带脚本的 HTML”，才算真正碰到难点：CEF 没有官方 Android 支持，Servo/Blitz 还不是成熟通用浏览器，剩下的只有系统 WebView（重新引入版本依赖）、外部浏览器（失去隔离与控制）或只读文本。
4. **“全链路完全没有浏览器引擎”与旧版交互式 HTML 预览不兼容**。后端截图仍然要 Chromium/Edge。只有只读文本抽取不需要任何浏览器引擎；它安全、小、跨三端，但看不见样式/交互/脚本渲染的内容。
5. **目前最稳妥、最符合旧安全边界的路径**：三端 Slint 客户端只做“静态文字默认阅读 + 查看源码”；交互式网页预览若用户确认还要，继续走 Windows/Linux 宿主的无界面 Chromium 截图/输入通道（宿主沿用现有 Hub 能力或等价重写），客户端用原生图像、Pointer、输入法控件接。不要为预览给主客户端加通用 WebView。设备现场另作一项需求决定；“独立浏览器”的持久登录、任意公网 HTTPS 和“所有已绑定设备可看可操作”的边界，和一次性网页预览完全不同。
6. **CEF 体积和平台都不合适首版**；**Servo 是正在活跃开发的 Rust 引擎，但截至 2026-12-11 的 0.9.0 仍以兼容性追平和原型为主，嵌入 Slint 未验证**；**Blitz 是 beta 的 HTML/CSS 渲染器，不提供完整 JS 浏览器**，不能替代“网页工程”的脚本。它们不应仅凭“纯 Rust、无 WebView”就选入首版。

---

## 1. 范围与证据口径

- 读到的入口与主证据：客户端 [`preview.tsx`](../../apps/client/src/preview.tsx)、[`files.tsx`](../../apps/client/src/files.tsx)、[`inspect.tsx`](../../apps/client/src/inspect.tsx)、[`rich-answer.tsx`](../../apps/client/src/rich-answer.tsx)、[`live-screen.tsx`](../../apps/client/src/live-screen.tsx)、[`live-list.tsx`](../../apps/client/src/live-list.tsx)、[`live-frame.tsx`](../../apps/client/src/live-frame.tsx)、[`use-live.ts`](../../apps/client/src/use-live.ts)、[`live-guide.tsx`](../../apps/client/src/live-guide.tsx)、[`navigation.tsx`](../../apps/client/src/navigation.tsx)。
- Hub/引擎：[`devices/preview/mod.rs`](../../apps/hub/src/devices/preview/mod.rs)、[`devices/preview/broker.rs`](../../apps/hub/src/devices/preview/broker.rs)、[`devices/windows/mod.rs`](../../apps/hub/src/devices/windows/mod.rs)、[`devices/windows/broker.rs`](../../apps/hub/src/devices/windows/broker.rs)、[`devices/windows/worker.rs`](../../apps/hub/src/devices/windows/worker.rs)、[`devices/windows/assist.rs`](../../apps/hub/src/devices/windows/assist.rs)、[`public/browser.rs`](../../apps/hub/src/public/browser.rs)、[`assistant/workspace/site.rs`](../../apps/hub/src/assistant/workspace/site.rs)。
- 运行器与协议：[`crates/runner/src/browser.py`](../../crates/runner/src/browser.py)、[`site.py`](../../crates/runner/src/site.py)、[`preview.rs`](../../crates/runner/src/preview.rs)、[`guest.rs`](../../crates/runner/src/guest.rs)、[`protocol/src/preview.rs`](../../crates/protocol/src/preview.rs)、[`protocol/src/windows.rs`](../../crates/protocol/src/windows.rs)、[`domain/src/static_page.rs`](../../crates/domain/src/static_page.rs)、[`domain/src/pages.rs`](../../crates/domain/src/pages.rs)。
- 旧宿主：[`desktop/windows.rs`](../../apps/hub/src/desktop/windows.rs)（wry/WebView2）、[`desktop/linux.rs`](../../apps/hub/src/desktop/linux.rs)（`xdg-open` 系统浏览器）、[`MainActivity.java`](../../apps/android/src/main/java/io/github/ann5t/personalagent/MainActivity.java) 与 [`AndroidManifest.xml`](../../apps/android/src/main/AndroidManifest.xml)。这些是**旧主客户端自己的 WebView 依赖**，不是本报告建议保留的东西；本报告问的是网页预览/设备现场还要不要 WebView。
- 测试：[`apps/client/tests/preview.spec.ts`](../../apps/client/tests/preview.spec.ts)（3 个 `test`）、[`apps/client/tests/live.spec.ts`](../../apps/client/tests/live.spec.ts)（2 个）。部分 `PA_TEST_SANDBOX` 用例需要本机真实浏览器，这次没有运行。
- 文档中的旧说法要小心：`README.md:348` 仍写“只支持 192 KiB 以内的 UTF-8 单文件”，`docs/开发与验证.md:154` 标题仍是“单文件网页预览”；**当前代码已支持 2 MiB 入口和最多 512 个静态资源/12 MiB 的网页工程包**，见 §2.4。本报告以 0.16.16 源码为准，这也说明不能让旧文档替用户定范围。

---

## 2. 旧行为：五个相关但不同的能力

### 2.1 一览

| 能力 | 从哪里进 | 在哪执行 | 运行/账号边界 | 什么时候结束 |
|---|---|---|---|---|
| 静态阅读 HTML | 资料卡 / 文件详情；源码折叠在“查看源代码” | 当前客户端 + 主服务解析，**不执行 HTML** | 无脚本、无网络、无 CSS | 离开页面即止 |
| 网页预览：单文件 / 回答 HTML | 文件详情或回答的 HTML 代码块 →“预览网页” | **Windows/Linux 主机**的临时无界面 Chromium/Edge | 新临时 profile、离线、`CSP sandbox`、没有登录状态 | 最长 10 分钟；45 秒无人看；`结束预览` |
| 网页工程预览 | `site.zip` 资料里点 HTML 入口 →“预览网页” | 同上 | 同上；只带入口目录及以下的静态资源 | 同上 |
| 助手 `check_webpage` | 设置里“允许助手自动检查离线网页”后，助手在回答中调用 | **Windows/Linux 主机**的离线浏览器 | 新浏览器/新上下文；只读本轮工作副本；不碰用户真实窗口 | 每次工具调用结束即销毁 |
| 设备现场：独立浏览器 | 侧栏“设备现场” / 设备设置的“浏览器和虚拟桌面” | **Windows/Linux 主机**的持久专用 Edge/Chromium | 可访问任意公开 HTTPS；**保留该专用 profile 的登录状态**；所有已绑定设备可看可接管 | 用户点“结束窗口”或主机关闭环境 |
| 设备现场：虚拟桌面 | 同上 | **Windows/Linux 主机**的 QEMU x86_64 虚拟机 | 专用磁盘副本；**无网络、无宿主文件、无剪贴板**；所有已绑定设备可看可接管 | 同上 |

### 2.2 静态阅读 HTML：默认安全，但不是渲染

- **源码事实**（[`crates/domain/src/pages.rs:19-61`](../../crates/domain/src/pages.rs#L19-L61)）：文案卡显示由 `<title>`/`<h1>` 得到的标题；正文从源文件**前 96 KiB**（按 UTF-8 字符边界截断）用 `dom_query` 解析，移除 `style, script, template, iframe, object, noscript, svg, canvas, [hidden], [aria-hidden=true]`，取 `body.formatted_text()`，合并空白后最多约 **2200 字符、24 行**，超出以省略号结尾。
- **这不是网页渲染**：不加载图片/样式表/字体，不执行 JS，也不是完整文本提取；依赖 JS 渲染的内容不会出现，CSS 隐藏的内容反而可能被读出（[开发与验证.md:166](https://github.com/Ann5t/personal-agent/blob/v0.16.16/docs/开发与验证.md#让原文易读核实本机模型返回的事实) 也明确承认）。没有正文时显示“这份网页没有可直接阅读的正文”。
- 详情页另有“查看源代码”的现有文本文件视图，**可在任意端安全显示源码**；它不是“运行”。文件详情只为最新、未归档的 `.html/.htm` 显示“预览网页”按钮（[`files.tsx:622-648`](../../apps/client/src/files.tsx#L622-L648)）。
- **在 Slint 里的含义**：需要的只是文本排版、滚动和可选的源码文本区；三端都能做，不需要 WebView、不需要图片解码、不需要脚本引擎。可以作为所有端、尤其 Android 的默认回退。

### 2.3 网页预览（单文件与回答中的 HTML）

**用户可做**：在 HTML 资料、回答中的 `html` 代码块、或 zip 里的 HTML 入口点“预览网页”。若没有已开启且可用的电脑，会提示去设置；有多台时自己选；屏幕显示将发送的文件/资源清单、设备、脚本会运行和“不使用登录状态”的提醒，最后点“打开一次”。一次只能有一个预览（同工作区），有别的预览要先结束。

**来源与校验（事实）**：

- `Source::Document { id, version }`：只接受最新版本、未归档的 `.html/.htm`、UTF-8、大小 ≤2 MiB；预览的是当时的版本，服务端在打开前再核对。
- `Source::Answer { message, html }`：只来自 role=assistant、phase=complete、未归档空间的消息；服务端验证完整消息正文（换行归一后）确实包含该 HTML 代码块文字，≤2 MiB；不自动运行，只有用户点“预览网页”。见 [`crates/storage/src/documents.rs:247-291`](../../crates/storage/src/documents.rs#L247-L291) 与 [`rich-answer.tsx:129-137`](../../apps/client/src/rich-answer.tsx#L129-L137)。
- 生成与目标的绑定：服务端对 `(source, title, 原文摘要)` 计算 key，并核对具体原文/版本，不是任意路径或任意 URL；一次 “Options → Begin” 的 consent ticket 两分钟内一次性使用，绑定调用者、原文 key 和可选目标列表；原文变更即失效。见 [`devices/preview/mod.rs:224-280`](../../apps/hub/src/devices/preview/mod.rs#L224-L280)、[`broker.rs:273-356`](../../apps/hub/src/devices/preview/broker.rs#L273-L356)。

**运行外壳（事实）**：

- 只在**非 Android** 的 Windows/Linux 主机启用：设置里“独立网页预览”开启时先用同一套浏览器跑通一个探针页面，再登记 ready；Android 无此设置（[`allowPreview` 在 Android 返回 null，`preview.tsx:55-70`](../../apps/client/src/preview.tsx#L55-L70)；Host 侧 `set_preview` 在 Android 直接拒绝）。
- 每次预览起新临时 profile/新 browser context（`disposeOnDetach`），会话内由内存提供 HTML；关闭后临时目录销毁。没有日常浏览器账号、历史、扩展或下载。见 [`browser.py:165-190`](../../crates/runner/src/browser.py#L165-L190)、[`preview.rs:46-164`](../../crates/runner/src/preview.rs#L46-L164)。
- 服务端只用 CDP 的**继承管道**（`--remote-debugging-pipe`，不是调试端口）；启动参数包括 `--headless=new`、临时 `--user-data-dir`、关闭后台网络/sync/扩展/更新、`--host-resolver-rules=MAP * ~NOTFOUND`、禁 QUIC 等。Windows 用 Job 限制进程数/内存（36、1536）；Linux 用独立进程组（[`preview.rs:56-164, 196-218`](../../crates/runner/src/preview.rs#L56-L164)）。
- 返回的 HTML 带 CSP：`sandbox allow-scripts; default-src 'none'; style-src 'unsafe-inline'; img-src data:; font-src data:; script-src 'unsafe-inline'; frame-ancestors 'none'; object-src 'none'; worker-src 'none'; connect-src 'none'; base-uri 'none'; form-action 'none'`，另有 Permissions-Policy 禁用相机/麦克风/定位/支付/USB/剪贴板等（[`browser.py:14-32`](../../crates/runner/src/browser.py#L14-L32)）。`allow-scripts` 意味着**页面内脚本会运行**，只是处在不透明 origin 的沙盒中；这正是 UI 要“只选可信内容”的原因。
- 外部网络：初始文档由管道返回，之后只兑现同源、内存中的白名单资源（图片/样式/脚本/字体等），其余请求拦截并计数；单文件模式下加载完后 `Network.setBlockedURLs(['*'])` 并设置离线网络。文档也明确承认**没有操作系统级的整机断网保证**，浏览器进程自身仍可能有后台流量（[开发与验证.md:158-160](https://github.com/Ann5t/personal-agent/blob/v0.16.16/docs/开发与验证.md#单文件网页预览)）。这是旧承诺的边界，不应在 Slint 版被夸大成“绝对断网”。
- 只读的“观察”模式与自动检查不同：对用户一次性预览，页面外部的 `observe` 从用户路径不可达；只有内置的离线 `check_webpage` 才会用隔离世界读取文字/控件。

**会话与安全状态机（事实）**：

- 一个工作区至多一个 session；`Options` 发现别的 source 正在预览时只返回 `other`，需用户“结束上一个预览”。
- 客户端默认旁观（能收到画面），点“接管”后才有输入权；接管租约 8 秒无续约就释放并丢弃排队输入；45 秒无人看、总时长 600 秒自动结束；首个画面等待 18 秒、后续响应 7 秒超时即视为断线。见 [`broker.rs:20-24`](../../apps/hub/src/devices/preview/broker.rs#L20-L24) 与 `timed_out()`。
- 每个输入都检查当前 revision、接管者身份（caller+viewer）、目标坐标/类型限制；同一时刻只允许一个执行中或排队动作；回执丢失时**直接作废会话，绝不补点/重放**（[`broker.rs:212-270, 358-417`](../../apps/hub/src/devices/preview/broker.rs#L358-L417)）。
- 可发送动作：`tap`、`scroll`（|dy| ≤ 700）、`size {wide}`（手机 360×560 / 电脑 1100×700）、`text`（≤512 字符且无控制字符）、`key`（仅 Enter/Tab/Backspace/Escape）；不包含 URL、文件、桌面、下载、新窗口、表单提交。见 [`protocol/src/preview.rs:52-97`](../../crates/protocol/src/preview.rs#L52-L97)。客户端另有本地放大/平移（捏合或“放大画面”）、长按拖出去再拖回不会误触发点击；这些只改变本机查看比例，发给页面的坐标按图片边界换算。
- 预览帧是 JPEG 的 base64，只允许两种精确尺寸，≤920,000 字节；不是视频流，靠约 470ms 的轮询刷新（忙碌时更密）。画面/文字/操作回执均受 `Frame.valid()`、`accepts()` 约束。

### 2.4 网页工程：文件夹 → 静态站 zip → 同一套预览

**它是什么**：测试标题就是“网页工程从文件夹进入真浏览器，先核对资源再打开，接管后按键有效”（[`preview.spec.ts:149`](../../apps/client/tests/preview.spec.ts#L149)）。项目里导入文件夹后得到 `site.zip`；在资料里打开 zip，看到 HTML 入口及文件列表，点“预览网页”。**它不是任意 Web 工程构建/开发环境**：不安装 npm 包、不跑构建命令、不提供服务器、不支持后端或表单提交；只是把构建好的静态目录送进同一个临时隔离浏览器。

**边界（事实，[`static_page.rs:12-113`](../../crates/domain/src/static_page.rs#L12-L113) 与 [`storage/documents.rs:229-243`](../../crates/storage/src/documents.rs#L229-L243)）**：

- zip ≤64 MiB；归档助手最多 4096 项、禁止符号链接/加密/重复路径；入口必须是可见的 `.html/.htm`，入口 HTML ≤2 MiB、合法 UTF-8。
- 只带**入口所在文件夹及下级目录**中扩展名为白名单的文件：`js/mjs/css/png/jpg/jpeg/gif/webp/ico/avif/svg/woff/woff2/ttf/otf`；跳过以 `.` 开头的路径段、`node_modules`、`__MACOSX`、`__pycache__`；其他文件（含 `.json`、`.txt`、源码、可执行程序、配置）不发送。测试里 `other.txt` 不出现于资源清单。
- 最多 512 个资源、合计 12 MiB；入口与所有资源以 `Page { html, assets }` 冻结。资源清单会在“打开一次”前显示（`offer.assets`）；只把列出的资源交给所选电脑。
- 因为只读内存资源、没有网络，JS 模块可以工作，跨域 fetch/XHR/WebSocket 等被 CSP/拦截挡住；如果要的是完整 Web 应用/后端，旧版并不支持。

**和单文件不同的只有来源**：之后走同一条 consent → worker → 隔离浏览器 → 截图/输入 → 过期状态机；会话仍按工作区全局只允许一个。

### 2.5 助手自动检查离线网页（`check_webpage`）

- **它是单独开关**：“允许助手自动检查离线网页”，只在主设备且网页预览已开启、自动检查已启用时可用；默认关闭（[`preview.tsx:113-137`](../../apps/client/src/preview.tsx#L113-L137)、[`devices/preview/mod.rs:278-290`](../../apps/hub/src/devices/preview/mod.rs#L278-L290)）。
- 助手在本轮工作副本中调用工具；`workspace/site.rs` 将工作树/补丁/生成文件的静态副本用同一个 `static_page::static_site` 冻结，**每次新起离线浏览器、不连接外网、不碰用户已登录窗口**。最多 8 步 `tap/scroll/text/key`；可要求手机或宽屏尺寸；返回尺寸、是否越界、脚本错误数、最后一帧的文字与最多 32 个可点击控件中心坐标；有看图模型时附最后一帧，指定文件名则作为 `.jpg` 成果保存（≤24 MiB 生成物预算）。见 [`workspace/site.rs:17-35, 132-252`](../../apps/hub/src/assistant/workspace/site.rs#L132-L252)。
- **权限**：工具每次通过 `page_permit()`，要求本机 opt-in 的随机 token 和当前活跃回答/修订匹配；预览设置一改、关闭或停用就“自动检查已停止或网页授权发生变化”。模型操作只在这个一次性离线副本里发生，**不是**对预览会话或设备现场窗口的自动点击。
- **测试**：`tools/verify-web-checks.py` 存在；本次未运行。

### 2.6 设备现场：独立浏览器与虚拟桌面

**入口与范围（事实）**：侧栏所有端都有“设备现场”（[`navigation.tsx:242-244`](../../apps/client/src/navigation.tsx#L242-L244)）；本机设置里的“浏览器和虚拟桌面”只在桌面端出现；`设备现场` 列表每 3 秒轮询可用的窗口和已有会话。执行者只能是 Windows 或 Linux——`window_device` 明确只接受这两个 platform，worker 在 Android 编译时不存在。Android 只是列表/画面/输入客户端。

#### 2.6.1 独立浏览器（持久专用 profile，非一次性预览）

- **用户可做**：在已开启的 Windows/Linux 主机上开启“独立浏览器”（Windows 要求 Edge；Linux 要求普通用户 + Chromium/Chrome/Edge + Python 3）。开启时警告：“所有已绑定的设备都能查看和操作这个环境，包括已登录的账号。”本地设置可选择域名解析（系统/Cloudflare/Google）。见 [`live-list.tsx:163-357`](../../apps/client/src/live-list.tsx#L163-L357)。
- **能力**：可以输入任意**公开 HTTPS** 网址（只接受 443，禁止 username/password、私网/本地主机名等，见 [`windows/mod.rs:176-188`](../../apps/hub/src/devices/windows/mod.rs#L176-L188)）；后退、重新加载、切 360×560 或 1100×700、点击/双击/右键/移动/拖动/滚动、按键、输入文本（服务端 ≤2048 字节）、轮询画面。浏览器 profile 在主机应用数据目录的 `windows/<uuid>` 下**持久化**，所以网站登录会保留；重新打开仍在。无新窗口（新 target 被关闭）、下载拒绝、文件选择被拦截、JS 弹窗自动取消、权限请求不授予；有认证的本机回环代理只允许公网 443 的 HTTPS CONNECT，TLS 仍由 Chromium 和站点端到端进行。见 [`site.py:1-17, 27-79, 103-188`](../../crates/runner/src/site.py#L27-L79) 与 [`public/browser.rs:1-127`](../../apps/hub/src/public/browser.rs#L1-L127)。
- **“所有已绑定设备都能看”的机制**：`window` 用配对连接凭据识别设备；任一已绑定设备可 `List` 和 `Start/View`；同一时间一个 holder（接管者）。*其他人*在有人接管、敏感、或画面未刷新时看到隐藏/不显示画面（`screen()` 的 `hide = !mine && (locked || private || !fresh)`）；交还后并且收到新帧才重新可见。接管要求无人持有且无 pending；交还要求当前持有者、画面新鲜且非敏感。超时常量：约 10 秒无心跳视为离线、12 秒不续约冻结接管权、建议 90 秒过期（[`windows/broker.rs:5-6, 115-151`](../../apps/hub/src/devices/windows/broker.rs#L115-L151)）。
- **敏感画面保护（启发式）**：在隔离 world 中只检查 field 类型：`input[type=password]`、`autocomplete` 含 one-time-code / cc- / password，或不能访问的 iframe，超过 32 个 frame 也视为敏感；结果记 `private`。此时非持有者看不到画面，不能“交还”，不能“请助手看/截图放入草稿”，不接受模型建议。它不读取值、cookie 或履历。不要把它当作“已脱敏/已审查”：UI 仍提醒避开敏感信息（[`site.py:136-171`](../../crates/runner/src/site.py#L136-L171)）。

#### 2.6.2 “请助手看”和截图

- “请助手看”只能在**当前无人接管**、画面新鲜、非敏感时选择支持图片输入的模型，把**这一帧整图 + 用户本次要求（≤2000 字）**一次性发给所选服务。不是发整段聊天历史，不自动带旧草稿；界面明确显示发送地址、模型。见 [`live-guide.tsx:70-168`](../../apps/client/src/live-guide.tsx#L70-L168) 与 [`assist.rs:82-175`](../../apps/hub/src/devices/windows/assist.rs#L82-L175)。
- 模型可以只回答文字，或通过唯一的 `suggest_input` 工具提出**恰好一步**建议：click / scroll / key / type（坐标/滚动/文本有限制；不允许 open URL、Power 或连续执行）。UI 显示“单击 (x,y)”等与原因；用户点“允许一次”才可能执行。执行前 broker 校验、worker 再按当前帧 hash 校验，画面变化/敏感/键不允许就不执行。模型单轮最多一次建议，不能宣称自己已执行。
- “截图放入对话”只把当前整帧作为 `.jpg` 附件加入**未发送草稿**（不自动发送、不自动给模型）；也只在无人接管且非敏感状态可用（[`live-screen.tsx:78-94, 252-273`](../../apps/client/src/live-screen.tsx#L78-L94)）。

#### 2.6.3 虚拟桌面

- 在设置里选一个 `.img`/`.raw`（512 的倍数的原始磁盘，≥512B），程序**复制**为专用 `guest.img`，以后只操作副本；不会改原镜像；可关闭并保留副本，或单独“清除专用数据”。需要 QEMU x86_64、约 1.5 GB 内存、2 vCPU；Windows 用 WHPX（失败回退 TCG），Linux 有 `/dev/kvm` 则 KVM 否则 TCG，Linux QEMU 带 `-sandbox on,obsolete=deny,...` 参数。
- 关键隔离事实：`-nodefaults -display none -serial none -monitor none -nic none`、无共享目录/剪贴板/设备直通、QMP 只走匿名管道、无 VNC；仅通过 QMP 发鼠标/键盘事件和 `system_powerdown`，用 `screendump` 取 PPM 再缩放/压 JPEG。**无网络**；文本仅可打印 ASCII（≤256 字节）；非 ASCII、剪贴板、拖放不支持。见 [`guest.rs:137-208, 273-399`](../../crates/runner/src/guest.rs#L137-L208)。
- 画面尺寸可超过 1280×960 时缩到 ≤1280×960；PPM ≤55 MiB、限制解码宽高和分配；没有密码字段检测（`private` 对 VM 始终 false）。因此“敏感页面”保护只对独立浏览器有效，虚拟桌面仍靠用户自己避免敏感内容。

---

## 3. 平台、依赖与旧证据

| 场景 | Windows | Linux | Android |
|---|---|---|---|
| 静态阅读 HTML | 有（React 客户端 + 主服务） | 有 | 有 |
| 一次性网页预览 / 网页工程 | 宿主（安装版 + Edge + 内置 Python） | 宿主（普通用户 + Chromium/Chrome/Edge + `/usr/bin/python3`，浏览器沙盒可用） | 仅远程控制端；无本机预览 |
| `check_webpage` | 主设备 opt-in | 主设备 opt-in | 无（主设备才能开启） |
| 设备现场：独立浏览器 | 宿主（Edge；持久专用 profile） | 宿主（Chromium/Chrome/Edge + Python 3） | 仅客户端 |
| 设备现场：虚拟桌面 | 宿主（QEMU x86_64 + WHPX/TCG） | 宿主（QEMU x86_64 + KVM/TCG） | 仅客户端 |
| 旧主界面本身 | wry + WebView2 | `xdg-open` 系统浏览器 | 系统 WebView 加载本机 loopback UI |

- Windows 预览的 Python 是随安装版带的 `python.exe`（`runner::windows::runtime()`），并找 Program Files 下的 `msedge.exe`；README 也写“Windows 需要安装版和 Edge”。便携版是否可用依赖其是否带 Python，本次未逐一验证。
- Linux：`programs()` 只找 `/usr/bin/python3` 和 `/usr/bin/chromium`、`google-chrome-stable`、`microsoft-edge-stable`、`chromium-browser`。旧文档明确 Linux 需普通用户和“支持沙盒的 Chromium/Chrome/Edge”。以 root 或没有浏览器沙盒的环境不满足旧依赖。
- 旧主客户端 WebView 版本依赖（Android minSdk 26/target 35、Chromium 79 构建目标、实测 WebView 83 的 Android 10 等）见 [`AndroidManifest.xml:3`](../../apps/android/src/main/AndroidManifest.xml#L3)、`docs/开发与验证.md:66` 与 `docs/releases/0.15.2.md:19`。这是 Slint 迁移的动机之一；**若为预览再嵌系统 WebView，就把同一类风险又带回来**。
- 旧的主机端浏览器执行与设备现场在本次研究中**没有读到用 Android 作宿主的路径**；`#[cfg(not(target_os = "android"))]` 的 worker 和 `window_device` 的 platform 判断都与这一点一致。

---

## 4. 若保留这些功能，Rust + Slint 客户端需要什么原生能力

下表只列**客户端**需要的能力（主机侧仍运行浏览器/QEMU，不要求 Slint 实现引擎）：

| 功能 | Slint 客户端需要 | 是否需要 WebView |
|---|---|---|
| 静态阅读 | HTTP JSON、文本排版/滚动、源码文本区、可选全选/复制 | 否 |
| 一次性网页预览 / 网页工程 | JPEG 解码与图片绘制；按图片比例适配/放大/平移/双指；Pointer 坐标换算；tap/scroll/点按；输入法文本输入与几个按键；轮询/超时/错误提示；显示资源清单、设备选择、状态 | 否 |
| 网页预览的“缩放查看” | 本机图片缩放/滚动、图片未变才允许点击的判定（旧版有）；不改变远端页面 | 否 |
| 设备现场 | 图片绘制、坐标映射；点击/双击/右键/移动/拖动/滚轮；输入法（浏览器文本）、虚拟桌面仅 ASCII 限制的提示；URL 文本框；模式选择；确认面板；截图加入草稿的图片缩略图；模型选择/任务输入 | 否 |
| `check_webpage` | 客户端无专用界面；只需应用设置开关、模型/会话能力与工具结果渲染 | 否（执行在 Hub 侧） |
| 宿主侧（可保持现有 Rust/Python/QEMU） | 启动并管理 Edge/Chromium 子进程与管道、冻结页面、CDP 截图/输入、Gate 代理、QEMU 进程；这些不需要 Slint 控件 | 不涉及 Slint |

- **所需原生输入法**不能省：旧预览的“输入测试文字”是普通文本框，能输入中文（`Input.insertText`）；设备现场的浏览器文本输入同理。Slint 的 LineEdit/TextArea 在 Windows/Linux/Android 的 IME 真机表现、密码框遮蔽（旧版用 `type=password` 遮蔽输入内容）都是待验证项。
- **图像性能**：轮询、JPEG base64 解码、每帧图片重绘、在高 DPI 与窄屏上缩放不抖动，是 Slint 需要实测的。旧版没有视频流/硬件解码，因此不要求视频解码。
- **不需要**：PDF、Markdown、公式渲染、文件选择器、剪贴板访问、下载、打印、书签、账号登录 UI。它们在旧网页预览/设备现场里要么没有，要么禁止（设备现场的临时文件选择也被拦截）。

---

## 5. 选项评估：不用通用 WebView 的可行替代

### 5.0 “不用 WebView”的两种解释

- **解释 A（推荐优先确认）**：Slint 主界面本身是原生控件，**不要在主客户端中嵌入通用 WebView**；宿主侧可以照旧用无界面 Chromium/Edge 做渲染，或者用户明确选择时交给外部浏览器。旧的交互式网页预览本来就是这种结构，因此 A 完全可行。
- **解释 B（更强）**：整个产品链都不出现任何通用浏览器引擎（包括宿主侧 Chromium 和外部浏览器）。那么交互式 HTML/网页工程就不能再做；只剩静态文字阅读、纯 Rust 的有限 HTML/CSS 渲染（尚不成熟）或重新实现引擎。**“不用通用 WebView”不等于“不用浏览器引擎”**，这个区别要在决策问题里问清楚。

### 5.1 对比总表

| 选项 | 支持平台 | 能力边界 | 许可证 | 体积/部署 | 安全与维护风险 |
|---|---|---|---|---|---|
| 系统 WebView 专用预览（wry：WebView2 / WebKitGTK / Android WebView） | Windows、Linux、Android；wry 对应系统件 | 完整 HTML/CSS/JS，可带 Cookie/登录（取决于专用 profile）；可作为独立预览控件 | wry Apache-2.0 OR MIT；WebView2 是微软条款；WebKitGTK 混合开源许可（BSD-2/LGPL 等）；AOSP WebView Apache-2.0，厂商 provider 另有条款 | Win 共享 Evergreen（缺失可装；Fixed >250 MB）；Linux 一个 WebKitGTK 包 amd64 安装约 92.6 MB + 大量依赖；Android 用系统组件，不增 APK 引擎 | 重新引入 WebView 版本/内核差异与浏览器攻击面；Slint+wry 的嵌入、事件循环、Wayland/Android Activity 集成未验证 |
| CEF（独立 Chromium 引擎） | 官方 Windows/Linux/macOS；**无官方 Android** | 完整 Chromium、CDP、可固定版本 | CEF BSD；Chromium 及第三方 notices | 应用大几百 MB 以上；首次构建下载约 1 GB/平台；需随 Chromium 安全更新重发 | 版本自管、构建/签名/沙盒复杂；Tauri 3 CEF 文档称 Windows 其运行时目前未启用 sandbox；本轮未验证自建 cef-rs 的 sandbox |
| Servo（Rust 引擎） | README 称 64-bit macOS/Linux/Windows/OpenHarmony/Android 有开发；servoshell Android 10+ | 有 `servo` 嵌入 API；兼容性仍在追平，文档称稀疏/WIP；0.9.0（2026-12-11）仍宣传新特性而非生产就绪 | MPL-2.0 | 未测；Rust 编译与资源多，实际体积未知 | 原型；网站兼容性/安全成熟度未知；接到 Slint 的 RenderingContext/event loop 工作未知 |
| Blitz（HTML/CSS 渲染器） | 有 Windows/macOS/Linux/Android browser 构建的 beta 项目 | **不是浏览器**：`blitz` HTML 入口“currently lacks interactivity”；不提供完整 JS；适合只读富样式内容/无 JS 站点 | 自研代码 MIT OR Apache-2.0；部分依赖 MPL-2.0 等 | 未测 | beta、多 bug；不能执行网页工程的 JS；“替代网页预览”不成立 |
| 外部浏览器打开 | Windows/Linux/Android（默认浏览器；Android Custom Tabs 也可） | 完整浏览器、可用用户现有登录状态；应用不能截屏、不能控制输入、不能保证隐私边界 | 浏览器各自许可；应用只调用系统 Intent/默认打开 | 几乎不增包体 | 页面在用户真实浏览器/profile 里，带其 Cookie/扩展/密码管理器；Android Custom Tabs 官方文档明确共享默认浏览器状态；难做一次性隔离；本地 HTML 还要自己起 loopback 服务或 `content/file` URI |
| 宿主侧 Chromium 截图 + 输入（旧方案） | 宿主 Windows/Linux；Android 仅客户端 | 完整 Chromium；真实 JS/CSS；受控；需要另一台电脑在线；点按/滚动/键盘可用，文字不可选、帧不是视频（轮询约 470ms，端到端延迟未实测） | 复用现有代码；依赖 Edge/Chromium、Python、QEMU 的许可需随包声明 | 已存在；不新增客户端引擎；宿主依赖体积未单独核算 | 现有状态机/测试有基础；但浏览器进程仍有后台流量、无 OS 级断网；需维护浏览器路径/版本；Windows 便携版依赖待确认 |
| 纯文本阅读 / 抽取 | 三端 | 只读文字；无样式/图片/JS；前 96 KiB 源、约 2200 字/24 行；安全确定 | 现有 `dom_query` 依赖；见现有第三方声明 | 最小，零新增引擎 | 不会执行脚本，最安全；信息损失大；仅适合阅读/核对 |

### 5.2 系统 WebView 作为“专用隔离预览”

**优点**：如果只是想要一个原生窗口里真正的 HTML 排版/表单/脚本视图，wry 在当前主流桌面无需我们带引擎：Windows 用 WebView2（Edge Chromium），Linux 用 WebKitGTK，Android 用系统 WebView。wry 的 README 列出 Windows/ macOS/ iOS/ Android/ Linux（Linux X11 用 winit；Wayland 需 GTK 路径）；Windows 支持 WebView2，Linux 需要 `libwebkit2gtk-4.1-dev` 和 GTK。wry 采用 Apache-2.0 OR MIT。

**必须一起考虑的代价和未知**：

- **平台内核并不同一**：Windows 是 Chromium/WebView2，Linux 是 WebKitGTK（wry 依赖 GTK3 的 4.1 API），Android 是设备上的 WebView provider。旧网页用 Chromium 测过的行为（CSP、模块、CSS、字体等）不等于 WebKitGTK 行为一致；Android 仍可能出现旧 WebView 的版本兼容问题（旧项目正为此维护过兼容）。
- **Windows 的 WebView2**：Windows 11 预装 Evergreen，绝大多数 Win10 也有；但并非保证每台都有，可引导安装。官方支持系统为 Win10 1709+（部分 LTSC）和 Windows Server 2016+。Evergreen 共享运行时、自动更新，应用不能固定其版本；固定版本单独打包 **>250 MB**，且需应用自己更新。其许可是**微软软件许可条款**（允许按条件随应用分发，含数据收集/ SmartScreen 告知等条款），不是 MIT/BSD；采用前法务需看具体条款。
- **Linux 的 WebKitGTK**：是一个完整的 WebKit 端口，有独立 Web 进程；WebKitGTK 6/GTK4 强制 bubblewrap 沙盒，4.1 也依赖 bubblewrap 等；取决于系统安装。Debian bookworm 的 `libwebkit2gtk-4.1-0` amd64 单包安装后约 92.6 MB，**另有** GTK3、GStreamer、ICU、Bubblewrap、xdg-dbus-proxy 等大量依赖。许可不是单一 MIT：Debian 版权文件显示默认 BSD-2-Clause，并混合 LGPL-2.1+、Apache-2.0 等；发布时要收集声明。Linux 桌面发行版/版本差、沙盒是否可用、Wayland 下 wry 子 WebView 的嵌入方式，都需单独实测（wry README：`build_as_child` 只支持 Windows、macOS、Linux X11）。
- **Android 的 WebView**：自 Android Lollipop 起是可更新的系统组件（WebView provider，APK/App Bundle），实际内核由设备/系统更新决定；AOSP WebView 是 Apache-2.0，但实际 OEM/Google provider 可能另有条款。wry README 要求 Android 生成 Kotlin 文件并将主 Activity 继承 `AppCompatActivity`（或生成的 WryActivity）；**Slint Android 的官方路线是 `NativeActivity`/android-activity，二者结合不是填一个控件**。是否可行、怎样把 WebView 放在 Slint 窗口里、是否可保持独立进程/生命周期，均未知，必须先做最小原型。
- **隔离不能只靠“专用”二字**：如果走这条路，必须独立临时 profile/context、不能挂任何 JS bridge（wry 的默认 IPC 也要关掉/不暴露）、禁止导航到任意 URL、阻断网络和本地文件、文件选择/弹窗/下载/权限拒绝，且不能与普通 Slint 业务窗口共享会话。旧 `browser.py` 用 CDP + CSP + 拦截做的事，换成 WebView 后要逐项重做；测试也要重写。浏览器内核的漏洞（RCE/沙盒逃逸）仍是产品攻击面，且 Android 不能控制用户多久没更新 WebView。
- **结论**：它能让“在客户端内直接渲染 HTML”，但只为这个功能重新依赖一套系统 WebView，和这次 Slint 迁移想摆脱“WebView 版本差异”的目标冲突；除非用户就是要“本机离线交互/内嵌表单”，否则不推荐为首选。

### 5.3 CEF（独立 Chromium）

- CEF 是 BSD 许可的 Chromium 嵌入框架（官方 README），有稳定 API、二进制分布、完整 Chromium 能力、CDP 与沙盒设施；适合需要**固定同一版 Chromium** 的桌面应用。
- 代价：包含 Chromium 的包体“数百 MB 以上”；Tauri 3 的 CEF 文档称首次构建每平台下载约 1 GB 的 CEF 分发，Windows/macOS 还要编译 C++ wrapper；需要跟 Chromium 安全节奏升级并重发。官方平台范围是 Windows/Linux/macOS，**CEF 不支持 Android**（Tauri 3 文档：CEF desktop only，mobile 继续 wry）；因此它无法独自满足全平台。
- 沙盒：Tauri 3 文档（2026-12-15）说其 CEF runtime 在 Linux 视发行版用户命名空间/setuid helper、macOS 总开沙盒；**其 Windows CEF runtime 目前 unsandboxed**（因为 Chromium M138 后只有官方 toolchain 的 binary 能建 sandbox broker），设为 Required 会启动失败。这是 Tauri 3 特定运行的说明，不能直接断言所有 cef-rs 集成，但说明“自带 CEF 就有沙盒”不是自动成立的；Windows 上的 sandbox 必须做原型/威胁评估。
- 还需评估 `cef-rs` 绑定、helper 子进程启动（同可执行文件 `--type=`）、签名、更新、崩溃处理与许可证/第三方 notices（包含编解码器等第三方条款）。首版不建议为一个预览功能引入。

### 5.4 Servo

- Servo 的 GitHub README **自己称“prototype web browser engine”**；当前在 64-bit macOS/Linux/Windows/OpenHarmony/Android 上开发。最近 release 是 2026-12-11 的 0.9.0（月度更新还提到 popovers、forms、Google Docs 需 experimental flags）。
- 它已有可嵌入的 `servo` crate：`ServoBuilder`、`WebViewBuilder`、`RenderingContext`/`WebViewDelegate`、输入事件注入；还提供 `OffscreenRenderingContext`/`SoftwareRenderingContext` 等。这使它成为“未来无需 Chromium 也能渲染真实网页”的候选，但[官方嵌入文档](https://book.servo.org/embedding/overview.html)明确说文档稀疏、WIP。许可证 MPL-2.0（文件头/仓库）。
- **未知**：对用户旧版页面（包括模块、CSP、现代 Web API、中文字体、IME、表单）实际的兼容率；安全跟踪/沙盒成熟度；在 Slint 窗口内如何共享/交出渲染上下文与事件循环的性能和稳定性；Windows/Linux/Android 三端的代码大小、启动/内存。没有 Slint + Servo 的最小原型；不能因为它是 Rust 就假定集成容易。
- 建议作为**观察/后续评估**，不作为首版依赖；如果保留的网页需求只是少数简单无 JS 页面，Blitz 或纯文本或许更轻。

### 5.5 Blitz / 其他纯 Rust HTML 渲染器

- Blitz（DioxusLabs）是 HTML/CSS 渲染引擎，README 称处于 **beta**，能渲染许多“no-JS”网站但仍有不少 bug；`blitz` HTML 入口“currently lacks interactivity”，Dioxus Native 才有 Dioxus 自己的事件。自研代码 MIT OR Apache-2.0（部分依赖 MPL-2.0 等），有 Windows/macOS/Linux/Android 的浏览器构建。
- **不能当网页预览的替代**：旧网页工程/`check_webpage`/网页预览都可能依赖 JS 运行（测试里按钮点击改文字、模块脚本、输入等），Blitz 当前没有完整 JS 执行。可作为“比纯文本更好看的无 JS 静态 HTML 渲染”候选，但用户是否需要、与 Slint 的渲染/无障碍集成成本均未知。
- 同理，自研 DOM/CSS/JS 引擎不可取；GeckoView 等也各有移动 OS 绑定与巨大体积问题，本轮未评估。

### 5.6 交给外部浏览器打开

- **做法**：把链接/本地页交给系统默认浏览器（Windows `ShellExecute`、Linux `xdg-open`、Android `ACTION_VIEW` / Custom Tabs）。完全不需要改客户端引擎，用户立刻有现代浏览器、扩展、PDF、视频和登录。Android Custom Tabs 由用户首选的浏览器提供渲染，官方文档明确它共享该浏览器的 Cookie、保存的密码、支付方式等状态。
- **代价（是产品边界变化，不只是实现细节）**：页面运行在用户日常 profile 中，可能自动带上其账号、扩展、密码管理器、代理；应用看不到也控制不了页面，无法取得截图、不能“交还/接管”、不能把画面发给模型、不能验证或阻止外发请求，也不能保证一次性隔离。对旧 `网页预览` 的“临时浏览器、不沿用日常登录状态、只本轮页面资源”的承诺是直接的违背；对“我只想读一份可信 HTML”可能反而更顺手。
- 本地 HTML 若用 `file://` 或 Android `content://` 交给浏览器，不同浏览器对本地文件/CORS/脚本限制不同；旧版本的“内存 HTML + CSP 沙盒”无法搬迁。若要保留 URL 但走 loopback 服务，需要新的本地 HTTP 服务与鉴权设计（旧 Android 主界面已是 loopback）。Android 上能否用指定专用 profile 不能保证；用 Chrome Custom Tabs 共享状态，用 WebView 又回到 WebView。
- **建议定位**：把它作为用户明确选择的“在系统浏览器里打开”出口（比如“用我自己的浏览器看/登录”），而不是静默替换“隔离网页预览”。需要用户确认接受“使用我的浏览器登录状态”这一变化。

### 5.7 宿主/后端渲染 + 截图/输入（旧方案本身）

- **为什么它不是“落后技术”**：它把完整的浏览器放在能运行它的 Windows/Linux 主机上（无界面 Edge/Chromium），用受限的 CDP 截图与输入回传；对客户端来说只是一张 JPEG 和几个向量。它已经具备旧版 preview 的 consent、one-time ticket、SHA-256 原文绑定、单会话、租约、revision、回执丢失不重放、CSP 沙盒、资源白名单、临时 profile、活跃检查等边界；这些不是从零设计。
- **对 Slint 的适配面小**：只需实现 §4 的图片/输入/时间提示；旧 React 的 DOM 手势、CSS 放大、可访问按钮等要重写，但不影响协议/安全状态机。三端（含 Android）都能作为客户端，因为不需要客户端运行 HTML。Android 不能离线本机渲染这一点仍旧存在。
- **限制（必须让用户知道）**：必须有开启预览且有 Edge/Chromium（+Python）的 Windows/Linux 电脑在线；最大 10 分钟、45 秒无人看结束、一次一个；是快照不是流媒体；约 470ms 轮询、点击/滚动有延迟；文本不能选中/复制、文件不能下载、表单不能提交；布局只支持 360×560 与 1100×700 两档；浏览器进程有自身后台流量，旧文档也承认无 OS 级整机断网；Windows 需安装版+Edge，便携版依赖待确认；Linux 需普通用户+浏览器沙盒；宿主 ARM64、无图形会话的 CLI 是否可启用，本次未验证。
- **重构边界**：旧代码目前从 `crates/runner` 的 Python 脚本 + `preview.rs`（include_str!）和 `devices/preview`、`devices/windows` 的 Rust 状态机组成。如果 Slint 版仍保留此能力，可以给新客户端提供同样的命令/帧协议，或先经现有 Hub HTTP API；不要因为换 UI 就丢弃这套边界（也可以借机简化）。

### 5.8 纯文本 / 离线抽取（作为三端基线）

- 旧版已有 `dom_query` 的静态阅读：不执行脚本、不加载网络，跨三端，安全且零新增运行时。对它做 Slint 原生文本显示是低成本、低风险的第一步。
- 局限要说清：只读前 96 KiB 源；最多约 2200 字/24 行（旧版是摘录，不是全文阅读，实际全文件/源码仍可查看）；无法看到样式、图片、交互和 JS 动态内容；CSS 隐藏内容可能被显示出来。如果需要“看清网页布局”，纯文本不够；如果只是“知道这页大概写什么/核对事实”，它够用且比执行脚本安全得多。
- 增强的纯 Rust 抽取（全文、标题/链接、代码块、表格等）是可选改进，不需要 WebView；不要把它包装成“网页渲染”。

### 5.9 所以“必须 WebView 吗？”

- 若保留旧版**在主机上运行并截图回传**的交互模式：**不需要在 Slint 客户端里嵌 WebView**；但 Windows/Linux 宿主仍然需要一个真正的浏览器引擎（已有 Edge/Chromium），这不是“零浏览器引擎”。
- 若要求在**本机（尤其 Android）离线**运行带脚本的 HTML：在“通用 WebView 完全禁止”的前提下，本轮没有找到生产就绪替代：CEF 无 Android 官方支持；Servo 仍是 prototype；Blitz 无 JS；外部浏览器会打破隔离和回传；纯文本不执行。可行选项只有系统 WebView（重新引入）或外部浏览器（改变边界），否则不要承诺该需求。

---

## 6. 推荐路径（供用户决定，不替他选需求）

以下按“改动/风险最小、与旧边界最兼容”排序，不是替用户宣布保留所有功能：

1. **先决定是否还要“执行网页”**。如果只是读 HTML 内容，Slint 三端原生静态阅读 + 源码视图即可；不需要任何浏览器/引擎。
2. **若用户需要带脚本/CSS 的交互式预览**：首选继续使用“宿主（Windows/Linux）渲染 + 截图/输入”这条已被旧版验证的通道。把它做成可选的电脑端能力；Slint Android 只做接收端。这样主客户端三端都不引入 WebView，功能/安全边界也最接近旧版。保留“一次性、临时 profile、不沿用账号、只发核对过的页面/资源”的旧预览承诺。
3. **设备现场单独决策**，不要因为“网页预览”要保留就顺带保留。若用户确实要“在手机操作另一台电脑的已登录浏览器”或“无网络虚拟机”，可以在宿主沿用现有 Edge/Chromium/QEMU 后端并给 Slint 新客户端重做画面与输入界面；其中“所有已绑定设备均可看可操作”、持久登录、AI 截图外发（需逐次同意）和安全边界需要用户明确接受。若只要“看网页”，一次性预览更合适；若只要“用自己浏览器登录”，外部浏览器更自然。
4. **系统 WebView 仅作为有边界的备选，不作默认**。只有在用户明确需要“在原生客户端内直接离线交互/表单/脚本”，并且接受版本差异/安全面/集成成本时，才做一个平台最小原型评估。优先缩窄范围为“仅专用预览窗口、仅可信本地网页、不能访问主机其他能力”。wry 的 Windows/Linux/Android 集成、Slint NativeActivity 的冲突、Wayland X11、Android provider 差异必须先验证。
5. **CEF / Servo / Blitz 暂不作为首版方案**。CEF 的数百 MB 体积、非 Android、自管 Chromium 安全更新/沙盒；Servo 尚在原型阶段；Blitz 无 JS。可以列入后续观察/实验：若以后用户明确需要本机丰富 HTML 且接受重量级引擎，再评估。
6. **外部浏览器作为明确选择的出口**，而不是偷偷替代隔离预览。例如提供“在系统浏览器打开”的链接给用户，但要先说明会使用日常浏览器的登录状态，且应用不再能截图/控制/发模型。
7. **不要迁回的旧实现细节**：不要直接把旧 React 的 `iframe`/DOM 注入搬到 Slint；不要为新 UI 暴露 JS bridge；不要声称纯文本就是网页渲染，或宿主截图提供“OS 级断网”。新 Slint 实现若保留旧协议，应重新通过同样的状态机/越界/丢失回执测试。

---

## 7. 需要用户回答的决策问题

请按“想要完成的工作”回答，而不是按“要不要 WebView”回答：

1. **网页预览对你主要是哪一种用途？** 看模型/助手生成的 HTML 结果；检查自己写的静态网页工程；还是要操作一个已登录网站的独立浏览器？三者可以只要其中一种。
2. **一份 HTML 对你什么程度算“能用”？** 只读文字和源码就够，还是必须看到样式/布局、点击按钮、填表、跑脚本？分别举一个真实例子。
3. **手机在离线/没有电脑在线时，需要自己运行带脚本的 HTML 吗？** 旧版 Android 做不到（只能读文字或远程控制电脑），你是否接受继续这个边界？若必须，你能接受“系统 WebView 只用于预览”“外部浏览器打开”“只读文本”这三者中的哪个，或宁可不做？
4. **“不用 WebView”是哪一种要求？** 只是不要用 WebView 搭整个主界面；还是也不允许后台用 Chromium/Edge 截图；还是连系统默认浏览器也不能用？这决定是否还有“与旧版同等”的交互式预览。
5. **预览是否必须保持“一次性隔离、不用我的日常浏览器登录状态、只看这次确认的页面/资源”？** 还是“直接用我的常用浏览器打开、带着账号”也能接受甚至更方便？后者就是外部浏览器路线，但将失去隔离、截图、接管和发模型的能力。
6. **交互式网页预览必须能在哪台设备上跑？** 你是否一直有一台 Windows/Linux 电脑可供开启“独立网页预览”？可接受每次最多 10 分钟、45 秒无人看就结束、一次一个预览、没有文本选中/下载/提交表单吗？可接受约半秒级画面延迟和两档尺寸吗？
7. **设备现场中，哪些是你真正需要的？** ① 手机操作另一电脑上已登录的独立浏览器；② 无网络 QEMU 虚拟桌面；③ 让可看图模型看当前画面并给一步建议；④ 截图放入草稿。还是这只是试验性积累，可以不进首版？
8. **对于设备现场，你能接受“所有已绑定设备都能查看和操作，包括已登录账号”吗？** 是否需要对每台设备/每个窗口单独授权？这是安全承诺问题，不是界面细节。
9. **如果保留交互式预览，你更在意哪一个代价？** 电脑必须在线；没有离线手机执行；依赖 Edge/Chromium 及其安全更新；或系统 WebView 的版本/包体/攻击面。请选你最不想承担的。
10. **外部浏览器打开是否可以作为一个功能保留？** 如果保留，你是否接受它会把页面交给日常浏览器的 Cookie/扩展/登录状态，并失去应用的隔离、截图和“接管”？
11. **助手自动检查离线网页（`check_webpage`）还要不要？** 它只检查本轮工作副本、最多 8 步、结果给模型（文字、坐标、可选截图）；这是“允许助手自动验证”的一部分，默认关闭。若保留，是否接受用宿主 Chromium 执行？
12. **首版优先级**：以上任何功能若需额外宿主依赖或新引擎，是否愿意推迟到后续版本？是否有哪一项是首版必须、不保留就不接受迁移的？

---

## 8. 未知、未验证与证据边界

- **没有做新原型**：未验证 Slint 窗口怎么容纳 wry/WebView，Windows/Linux/Android 三端的事件循环/生命周期、图片刷新、IME、无障碍、触摸手势、性能、内存均未实测。wry 的 Android AppCompatActivity 要求与 Slint 的 NativeActivity 路线如何共存未知。
- **没有重新测量体积**：本文外部体积是官方/发行版数据（WebView2 Fixed >250MB；WebKitGTK 单包约 92.6MB，不含依赖；CEF 数百 MB、首次构建下载约 1GB）；不是本项目打包后的增量。Servo/Blitz 的体积/启动/内存未测。
- **外部兼容性未知**：Servo 对目标真实网页的兼容性、安全补丁响应与沙盒情况；Blitz 对中文/表单/无障碍的实际质量；CEF 自建（cef-rs）在 Windows 的 sandbox 是否可行；WebKitGTK 与 Chromium 的差异。均需最小测试页清单实测，不能从“支持 HTML5”推断。
- **许可证/合规需法务复核**：WebView2 是微软条款；WebKitGTK/CEF/Chromium 含多份第三方许可与编解码器条款；Android WebView provider 由设备/Google 条款约束。这里只列本轮查到的概览，不构成法律意见。
- **旧安全边界不是绝对**：旧文档承认离线预览没有 OS 级整网断网；设备现场的 privacy 只按字段类型启发式判断，未必覆盖所有敏感页；旧 README 自己也写未做独立安全审计。Slint 迁移必须保留“不夸大安全保证”的写法。
- **旧文档/代码不一致**：README 的 192 KiB/单文件、产品/开发文档的“单文件”标题 与代码的 2 MiB + 网页工程资源已经不一致；应以当前代码与测试为准，并修正新文档口径。
- **宿主平台边界未全验**：预览/设备现场只写到 Windows/Linux 宿主；ARM64 主机、无图形会话的 Linux、便携版 Windows 是否带 Python、真实多设备并发，本次没有新验证，不能报告为已支持。
- **本次没有运行**旧测试；只是读到了测试意图。任何“已有测试通过”的说法都是以前版本发布记录，不是本次验证。

---

## 9. 来源与证据

### 9.1 仓库内（相对本文件）

- 客户端入口与行为：[`apps/client/src/preview.tsx`](../../apps/client/src/preview.tsx)、[`files.tsx`](../../apps/client/src/files.tsx)、[`inspect.tsx`](../../apps/client/src/inspect.tsx)、[`rich-answer.tsx`](../../apps/client/src/rich-answer.tsx)、[`live-screen.tsx`](../../apps/client/src/live-screen.tsx)、[`live-list.tsx`](../../apps/client/src/live-list.tsx)、[`live-frame.tsx`](../../apps/client/src/live-frame.tsx)、[`use-live.ts`](../../apps/client/src/use-live.ts)、[`live-guide.tsx`](../../apps/client/src/live-guide.tsx)、[`navigation.tsx`](../../apps/client/src/navigation.tsx)。
- 协议与限制：[`crates/protocol/src/preview.rs`](../../crates/protocol/src/preview.rs)、[`crates/protocol/src/windows.rs`](../../crates/protocol/src/windows.rs)、[`crates/domain/src/static_page.rs`](../../crates/domain/src/static_page.rs)、[`crates/domain/src/pages.rs`](../../crates/domain/src/pages.rs)、[`crates/storage/src/documents.rs`](../../crates/storage/src/documents.rs)。
- 宿主与引擎：[`apps/hub/src/devices/preview/mod.rs`](../../apps/hub/src/devices/preview/mod.rs)、[`broker.rs`](../../apps/hub/src/devices/preview/broker.rs)、[`worker.rs`](../../apps/hub/src/devices/preview/worker.rs)、[`apps/hub/src/devices/windows/`](../../apps/hub/src/devices/windows/)、[`apps/hub/src/public/browser.rs`](../../apps/hub/src/public/browser.rs)、[`crates/runner/src/`](../../crates/runner/src/)、[`apps/hub/src/assistant/workspace/site.rs`](../../apps/hub/src/assistant/workspace/site.rs)。
- 测试：[`apps/client/tests/preview.spec.ts`](../../apps/client/tests/preview.spec.ts)（含第 149 行网页工程）、[`apps/client/tests/live.spec.ts`](../../apps/client/tests/live.spec.ts)、[`apps/hub/src/devices/preview/tests.rs`](../../apps/hub/src/devices/preview/tests.rs)、[`apps/hub/src/devices/windows/tests.rs`](../../apps/hub/src/devices/windows/tests.rs)。
- 旧文档：[`docs/产品与交互.md`](../产品与交互.md)（P9/P10）、[`docs/开发与验证.md`](../开发与验证.md)（单文件网页预览、缩放、设备执行）、[`docs/slint-migration.md`](../slint-migration.md)、[`GLOSSARY.md`](../../GLOSSARY.md)、[README.md](https://github.com/Ann5t/personal-agent/blob/v0.16.16/README.md#在手机上试一下网页)。
- 旧宿主本身的 WebView：[`apps/hub/src/desktop/windows.rs`](../../apps/hub/src/desktop/windows.rs)、[`desktop/linux.rs`](../../apps/hub/src/desktop/linux.rs)、[`apps/android/.../MainActivity.java`](../../apps/android/src/main/java/io/github/ann5t/personalagent/MainActivity.java)。

### 9.2 外部资料（均在 2026-12-15 核对）

- Microsoft： [Introduction to Microsoft Edge WebView2](https://learn.microsoft.com/en-us/microsoft-edge/webview2/)（支持的 Windows 版本列表）；[Evergreen vs. fixed version](https://learn.microsoft.com/en-us/microsoft-edge/webview2/concepts/evergreen-vs-fixed-version)（预装/自动更新/固定版本差异）；[Distribute your app and the WebView2 Runtime](https://learn.microsoft.com/en-us/microsoft-edge/webview2/concepts/distribution)（Fixed Version binaries >250 MB、Evergreen bootstrapper ~2MB）；[Microsoft Edge WebView2 software license terms](https://learn.microsoft.com/en-us/legal/configmgr/microsoft-edge-webview2)（微软条款、数据收集/SmartScreen 等）。
- wry：[tauri-apps/wry README](https://github.com/tauri-apps/wry)（Windows WebView2/Linux WebKitGTK/Android 要求/AppCompatActivity/`build_as_child` 仅 X11）；crate 许可证 Apache-2.0 OR MIT（[crates.io 版本页](https://crates.xuanwu.openatom.cn/crate/wry?version=0.57.3)）。
- WebKitGTK：[webkitgtk.org](https://webkitgtk.org/)（WebKit 端口、Web 进程分离）；[Debian `libwebkit2gtk-4.1-0` 包页](https://packages.debian.org/bookworm/libwebkit2gtk-4.1-0)（amd64 2.50.6 安装后 92,597.0 kB，及依赖）；[Debian webkit2gtk copyright](https://sources.debian.org/src/webkit2gtk/latest/debian/copyright/)（BSD-2 默认 + 大量其他许可）；[WebKitGTK sandbox docs](https://webkitgtk.org/reference/webkit2gtk/2.42.2/method.WebContext.set_sandbox_enabled.html) 与 [GTK4 sandbox mandatory](https://webkitgtk.org/reference/webkit2gtk/2.39.5/migrating-to-webkitgtk-6.0.html)。
- CEF：[chromiumembedded/cef README](https://github.com/chromiumembedded/cef)（BSD、Chromium、二进制发行）；[Tauri 3 CEF 文档](https://v3.tauri.app/develop/cef/)（desktop only、体积数百 MB、首次构建约 1GB/平台、平台 sandbox 说明）。
- Servo：[servo/servo README](https://github.com/servo/servo)（prototype、平台清单）；[servo crate API](https://doc.servo.org/servo/index.html)（嵌入所需对象与过程）；[Embedding overview](https://book.servo.org/embedding/overview.html)（文档 WIP）；[Servo 0.9.0 release 摘要](https://servo.org/blog/2026/12/11/servo-0.9.0-release/)；MPL-2.0 文件头（servo 源文件）。
- Blitz：[DioxusLabs/blitz README](https://github.com/dioxuslabs/blitz)（beta、no-JS、HTML 入口无交互、Android 构建、MIT/Apache 许可）。
- Android：[使用 Web 内容的官方概览](https://developer.android.google.cn/develop/ui/views/layout/webapps?hl=en)（WebView vs Custom Tabs、推荐场景）；[Custom Tabs 概览](https://developer.android.google.cn/develop/ui/views/layout/webapps/overview-of-android-custom-tabs?hl=en)（默认浏览器引擎、共享 Cookie/密码/支付/地址状态）；[Chromium WebView providers](https://chromium.googlesource.com/chromium/src/+/main/android_webview/docs/webview-providers.md)（Lollipop 起 WebView 是可更新系统组件）；AOSP WebView 框架的 Apache-2.0 文件头（例如 [frameworks/webview Android.mk](https://android.googlesource.com/platform/frameworks/webview/+/95e900d8a06d741a0b0127020172e7544cf0a0f8/Android.mk)）。
- 旧版的原生 WebView 宿主依赖（迁移动机）：`docs/slint-migration.md` 中的 Windows/Android WebView 依赖记录与 `docs/开发与验证.md:60-66` 的“为什么这一轮选系统 WebView”。

---

*本文只回答“旧版实际做什么、有哪些选择、哪些事实/未知”。是否保留哪些功能、用哪种边界，留给用户按第 7 节的问题确认；确认前不把这些旧功能自动当成 Slint 首版的验收。*
