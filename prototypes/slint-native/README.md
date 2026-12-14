# Slint 原生外壳原型（非生产）

这是用于验证 Slint 技术路线的**独立最小原型**，不是当前个人助手客户端，也没有接入主服务、登录、对话、资料或任何用户数据。正式用户界面仍是 `apps/client`，请勿把本原型当成已完成迁移。

已验证：Rust 1.100.1 + Slint 1.19.1（Cargo.lock 锁定），Windows x64 release 构建成功，生成约15 MB的可执行文件，实际启动了带标题“个人助手 · Slint 原生原型”的原生窗口，包含原生输入框/按钮/状态文字，不启动WebView2。

复现（在仓库外选择一个构建缓存目录）：
```powershell
$env:CARGO_TARGET_DIR='D:\\some-cache'
cargo build --release --manifest-path prototypes/slint-native/Cargo.toml
& "$env:CARGO_TARGET_DIR\release\slint-native-spike.exe"
```

限制：没有调用Hub接口、没有账号/权限/设备状态；没有测试Android/Linux构建；没有验证读屏器、输入法、复杂文本/公式/PDF、长列表性能；不包含在根workspace或现有CI中。

许可证注意：Slint不是MIT。官方licensing说明允许开源应用用GPLv3，或闭源桌面/移动/Web应用用带署名的Royalty-free许可证，或商业许可证。把Slint编入对外分发的应用前，必须选定并履行对应义务；仓库根目录 LICENSE 的 MIT 只覆盖本项目自有代码，不自动覆盖第三方依赖。详见 docs/slint-migration.md。
