# Slint 原生数据视图试点（非生产）

这是用户决定先试点的 **Slint 只读数据视图**，不是当前个人助手客户端，不随正式客户端构建，也没有账号/发送/附件/登录/数据库写入。正式客户端仍是 `apps/client`（React/WebView）。用户已于2026-12-15选择 GPLv3 路线；在正式编入并分发前须履行GPLv3组合许可义务，见 `docs/slint-migration.md`。

## 当前原型做什么

- 读取一份真实本地 Hub 0.16.15 API 导出的 `overview` 快照（`sample-overview.json`，300个测试项目；由本地 API 实际创建/导出，不含真实用户数据）。
- Slint `VecModel` + `ListView` 显示300个项目；点击任意行更新右侧详情（标题/id/kind/revision）。
- 中文 `LineEdit` 绑定关键字输入，回调过滤 `project-titles` / `project-summaries`；`PA_SLINT_SELF_TEST=1` 时自测 `"300"` 过滤为1条并选中正确项目。
- 不启动 WebView。

## 构建/运行（仓库外选一个构建缓存）
```powershell
$env:CARGO_TARGET_DIR='D:\some-cache'
cargo build --release --manifest-path prototypes/slint-native/Cargo.toml
& "$env:CARGO_TARGET_DIR\release\slint-native-spike.exe"
```
默认读取编译时同目录的 `sample-overview.json`；可用 `PA_SLINT_SNAPSHOT` 指向另一个由 Hub API 导出的 overview JSON。设 `PA_SLINT_READY_FILE` 可在 `show()` 后写启动耗时。`[workspace]` 为空是故意的：本crate必须独立于正式根workspace（不是产品依赖）。

## 实测摘要（2026-12-15）

- release可执行文件15,138,816字节（Slint 1.19.1锁定）。原始编译后的首次就绪文件935.6ms，之后3次381.7/354.2/343.7ms；工作集合计初120.62MB、随后约110.7MB。
- 同300项目数据目录启动正式0.16.15 React/WebView：主窗口出现约50–115ms（只是窗口出现，不是可操作），但主进程+6个WebView2子进程工作集合计约401–404MB。
- 以上不是公平全产品对比：Slint只做只读列表示例，React包含全部功能。尚无go/no-go结论；仍缺同功能页面、流式/长文本/图片、IME/读屏/高DPI/Android实测。

限制：没有接入活Hub认证/写入，不处理流式回答、Markdown、图片、PDF、附件、设备权限或Windows ARM64/Linux/Android；没有外审。截图见工作台交接目录，不属于repo正式界面。
