# Slint 原生客户端：迁移评估与阶段 0 原型

日期：2026-12-15。用户选择把 Slint 作为下一阶段原生界面技术方向，用于降低当前 React/WebView 客户端对 Windows WebView2 和 Android 系统 WebView 版本的依赖。本文记录事实、风险、验证结果和下一步；**当前正式客户端仍是 `apps/client`，尚未迁移。**

## 1. 官方支持与能解决什么

- Slint 是 Rust 原生 GUI 工具包。最小原型在当前 Windows x64 上使用 Slint 1.19.1 编译并实际创建了原生窗口，不启动 WebView2。
- 官方 Android 文档：<https://docs.slint.dev/latest/docs/slint/guide/platforms/mobile/android>。典型方式是把应用做成库并打包为 `android.app.NativeActivity`（或其子类），使用 `android-activity` 桥接 Android 生命周期；Skia 渲染器预构建二进制要求 NDK r30 或更新，旧 NDK 需自行构建 Skia。不是可以不加改造就把当前 Java/WebView Activity 换一个控件的简单替换。
- Linux 桌面仍需要图形会话/窗口系统，无界面服务器主服务仍需终端/Web界面，因此 Web 客户端不能立刻全部删除。
- 结论：Slint 可以消除“系统 WebView 版本差异”这一条风险，但不能得出“没有支持问题”；它把风险转移到字体排版、IME、高DPI、触摸手势、无障碍、图形后端、Android 生命周期和长列表性能等。Windows ARM64 真机、多 Android 版本、Linux 图形环境仍需单独验证。

## 2. 许可证前提（必须先决策）

Slint 官方 licensing 说明（2026-12-15 核对）：<https://github.com/slint-ui/slint/blob/master/ai-plugins/skills/slint/reference/licensing.md>。Slint 是 GPLv3 / Royalty-free License / Commercial License 三选一，不是MIT：
- 开源应用可按 GPLv3 使用；应用自有源码可保持 MIT，但与 Slint 组合后对外分发的成品须遵守 GPLv3。当前项目已经采用 MIT，若编入 Slint并分发二进制，需要在发布说明/许可清单明确整个二进制组合的 GPLv3 义务，或
- 按 Royalty-free License（面向闭源桌面/移动/Web应用，不含嵌入式）使用时必须按条款展示 Slint（如在 About 对话框放 AboutSlint 或网站 badge），需逐条确认其条款；或
- 购买商业许可用于不满足上述模式的闭源/嵌入式分发。
本阶段的 `prototypes/slint-native` 尚未进入正式构建、未改变当前0.16.0 MIT代码/二进制依赖；在明确选定许可路径前，不应把 Slint 直接并入正式客户端或发布包。

## 3. 本阶段实际完成的验证

位置：`prototypes/slint-native/`（独立Cargo工程，不在根workspace，不影响现有CI/构建）。
- 环境：Windows x64、Rust 1.100.1、Cargo.lock锁定 Slint 1.19.1（i-slint-core/backend-winit/femtovg等）。完整release编译成功。
- 可执行文件 `slint-native-spike.exe` 15,076,864字节（本机临时构建缓存，不提交产物）。
- 实际用 `Start-Process` 启动它：进程保持运行，`MainWindowTitle=个人助手 · Slint 原生原型`，`MainWindowHandle`非零；随后只关闭自己启动的进程。
- 原型界面包含标题、说明、原生 LineEdit、两个 Button、点击后动态状态文字，用于验证最小事件/属性绑定可编译。它不读取Hub API、不访问数据库、不处理认证，不包含业务功能。

## 4. 为什么不能明天直接“全量切完”

当前客户端是大型 React/TypeScript 应用：项目/对话/多端同步/流式回答/Markdown/公式/PDF/表格/图片/压缩包、抽屉手势与拖拽、权限确认/长任务/设备页/设置/备份等。164项自动回归和大量CSS可访问性修复都面向浏览器DOM。改为Slint意味着：
- 布局、组件、状态管理、样式、焦点/键盘/读屏、触控/拖拽交互全部用 `.slint` + Rust重写；
- 现有 Playwright/DOM测试不可直接复用，需要新的原生UI自动化与无WebView验收；
- Android的Java宿主、通知、分享、文件选择器、语音、WebView调试桥等已有能力需要逐个接入Slint NativeActivity或保留必要的原生桥；
- 新依赖增加构建时间、二进制体积、安全审计/许可证/升级维护面。因此按阶段推进，不删除已验证的WebView客户端。

## 5. 后续阶段与验收门槛

- 阶段0（本轮）：官方文档+许可证审查；独立Windows最小原生原型编译运行；本说明。**已完成，但只是可行性，不是功能对等。**
- 阶段1（待做）：先确定Slint许可路径；在独立crate中做只读连接示例：显示主服务地址/设备状态/只读本地模拟数据，不接触用户真实密钥；自动测试窗口模型逻辑。
- 阶段2：在Windows优先做真实连接：与当前Hub认证/项目读取对接；对话渲染先从纯文本与基础 Markdown 开始，保留Web fallback；独立评审可用性。
- 阶段3：跨平台验证Windows/Android/Linux；对比启动、内存、输入法、无障碍、长列表，以及同样安全边界；通过后才允许把默认安装包切换到Slint。
- 退出条件：旧客户端不可在未过对等检查前被删除；真实账号/真机/无障碍未验前只称实验原型。
